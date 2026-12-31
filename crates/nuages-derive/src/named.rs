//! Compile a result struct to the same typed projections, joins and
//! prefetches a caller can construct explicitly. Do not generate SQL.
use super::{option_name, runtime};
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use std::collections::BTreeSet;
use syn::{
    Data, DeriveInput, Error, Fields, GenericArgument, Ident, Path, PathArguments, Result, Token,
    Type, parenthesized, punctuated::Punctuated,
};

enum Through {
    Fields {
        model: Path,
        parent: Ident,
        child: Ident,
    },
    Relation(Path),
}

#[derive(Default)]
pub(super) struct Options {
    pub(super) column: Option<Ident>,
    pub(super) display: bool,
    pub(super) one: Option<Type>,
    pub(super) many: Option<Type>,
    via: Option<Ident>,
    through: Option<Through>,
    query: Option<Path>,
    links: Option<Path>,
}

impl Options {
    pub(super) fn shorthand(field: &mut syn::Field, relation: Option<&Type>) -> Result<Self> {
        let mut options = Self::attributes(field)?;
        if let Some(ty) = relation
            && options.one.is_none()
            && options.many.is_none()
        {
            if wrapped(ty, "Vec").is_some() {
                options.many = Some(syn::parse_quote!(_));
                field.attrs.push(syn::parse_quote!(#[from_query(many)]));
            } else {
                options.one = Some(syn::parse_quote!(_));
                field.attrs.push(syn::parse_quote!(#[from_query(one)]));
            }
        }
        options.validate(field)
    }

    fn attributes(field: &syn::Field) -> Result<Self> {
        let mut options = Self::default();
        let mut seen = BTreeSet::new();
        for attr in field
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("from_query"))
        {
            attr.parse_nested_meta(|meta| {
                match option_name(&meta, &mut seen)?.as_str() {
                    "column" => options.column = Some(meta.value()?.parse()?),
                    "display" => options.display = true,
                    "one" | "many" => {
                        let target = if meta.input.peek(Token![=]) {
                            meta.value()?.parse()?
                        } else {
                            syn::parse_quote!(_)
                        };
                        if meta.path.is_ident("one") {
                            options.one = Some(target);
                        } else {
                            options.many = Some(target);
                        }
                    }
                    "via" => options.via = Some(meta.value()?.parse()?),
                    "query" => options.query = Some(meta.value()?.parse()?),
                    "links" => options.links = Some(meta.value()?.parse()?),
                    "through" if meta.input.peek(Token![=]) => {
                        options.through = Some(Through::Relation(meta.value()?.parse()?));
                    }
                    "through" => {
                        let args;
                        parenthesized!(args in meta.input);
                        let model = args.parse()?;
                        args.parse::<Token![,]>()?;
                        let parent = args.parse()?;
                        args.parse::<Token![,]>()?;
                        let child = args.parse()?;
                        if !args.is_empty() {
                            return Err(args.error("expected through(Link, parent, child)"));
                        }
                        options.through = Some(Through::Fields {
                            model,
                            parent,
                            child,
                        });
                    }
                    _ => return Err(meta.error("unknown projection option")),
                }
                Ok(())
            })?;
        }
        Ok(options)
    }

    fn validate(self, field: &syn::Field) -> Result<Self> {
        let options = self;
        let fail = |message| Error::new_spanned(field, message);
        if options.one.is_some() && options.many.is_some() {
            return Err(fail("choose one or many for a relation"));
        }
        if options.many.is_some() {
            if options.column.is_some() || options.via.is_some() == options.through.is_some() {
                return Err(fail(
                    "many needs via = parent, through = Model::RELATION or through(Link, parent, child)",
                ));
            }
        } else if options.via.is_some() || options.through.is_some() {
            return Err(fail("via and through require many"));
        }
        if options.links.is_some() && options.through.is_none() {
            return Err(fail("links requires through"));
        }
        if options.one.is_some() || options.many.is_some() {
            if options.display {
                return Err(fail("display requires a scalar field"));
            }
        } else if options.query.is_some() {
            return Err(fail("query requires one or many"));
        }
        Ok(options)
    }
}

fn wrapped<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    if let Type::Path(path) = ty
        && let Some(segment) = path.path.segments.last()
        && segment.ident == wrapper
        && let PathArguments::AngleBracketed(args) = &segment.arguments
        && args.args.len() == 1
        && let Some(GenericArgument::Type(inner)) = args.args.first()
    {
        return Some(inner);
    }
    None
}

// The underlying Selection supports tuples of up to eight elements, including
// other tuples. Keep wider named structs on the same single SELECT.
fn tuple(values: &[Tokens]) -> Tokens {
    if values.len() <= 8 {
        return quote!((#(#values,)*));
    }
    let (head, rest) = values.split_at(7);
    let tail = tuple(rest);
    quote!((#(#head,)* #tail))
}

fn query(rt: &Tokens, model: &impl quote::ToTokens, factory: &Option<Path>) -> Tokens {
    match factory {
        Some(path) => quote!(#path()),
        None => quote!(<#model as #rt::Model>::query()),
    }
}

pub(super) fn expand(input: DeriveInput) -> Result<Tokens> {
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(
            input.generics,
            "use a concrete projection type",
        ));
    }
    expand_projection(input)
}

pub(super) fn expand_projection(input: DeriveInput) -> Result<Tokens> {
    let name = &input.ident;
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(
            name,
            "FromQuery requires a named struct",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(Error::new_spanned(name, "FromQuery requires named fields"));
    };
    let mut models = Vec::new();
    for attr in input
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("from_query"))
    {
        models.extend(attr.parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)?);
    }
    if models.is_empty() {
        return Err(Error::new_spanned(
            name,
            "declare a source with #[from_query(Model)]",
        ));
    }
    let rt = runtime(None)?;
    let mut columns = Vec::new();
    let mut bindings = Vec::new();
    let mut outputs = Vec::new();
    let mut setup = Tokens::new();
    let mut joins = Tokens::new();
    let mut batches = Vec::new();
    let mut joined = Vec::new();
    let mut fetched = Vec::new();

    for (i, field) in fields.named.iter().enumerate() {
        let output = field.ident.as_ref().expect("named field");
        let binding = format_ident!("__nuages_value_{i}");
        let opts = Options::attributes(field)?.validate(field)?;
        let column = opts.column.as_ref().unwrap_or(output);
        let Some(target) = opts.one.as_ref().or(opts.many.as_ref()) else {
            columns.push(quote!(__nuages_parent.#column));
            bindings.push(quote!(#binding));
            outputs.push(if opts.display {
                quote!(#output: ::std::string::ToString::to_string(&#binding))
            } else {
                quote!(#output: #binding)
            });
            continue;
        };
        let optional = wrapped(&field.ty, "Option");
        let view = if opts.one.is_some() {
            optional.unwrap_or(&field.ty)
        } else {
            wrapped(&field.ty, "Vec").ok_or_else(|| {
                Error::new_spanned(&field.ty, "expected Vec<RelatedView> for many")
            })?
        };
        let fields = format_ident!("__nuages_fields_{i}");
        let targets = format_ident!("__nuages_query_{i}");
        let source = query(&rt, target, &opts.query);
        let child_columns = if matches!(target, Type::Infer(_)) {
            setup.extend(quote! {
                let (#targets, #fields) = #rt::ProjectionRoot::source::<#view>(#source);
            });
            quote!(#fields)
        } else {
            setup.extend(quote! { let #targets: #rt::QuerySet<#target> = #source; });
            quote!(<#target as #rt::Model>::cols())
        };
        if opts.one.is_some() {
            let join = if optional.is_some() {
                quote!(__optional)
            } else {
                quote!(__required)
            };
            joins.extend(quote!(.#join::<#target, #view>(__nuages_parent.#column, &#targets)?));
            joined.push(binding.clone());
            outputs.push(quote!(#output: #binding));
        } else {
            // Joined targets validate their own predicates in the SQL
            // writer. A collection factory is a separate query.
            if opts.query.is_some() {
                setup.extend(quote! { #rt::ProjectionRoot::check_input(&#targets)?; });
            }
            let projection = quote!(&#targets.select::<#view>());
            if let Some(Through::Relation(relation)) = &opts.through {
                let links = format_ident!("__nuages_links_{i}");
                let link_query = match &opts.links {
                    Some(factory) => quote!(#factory()),
                    None => quote!(#relation.links()),
                };
                setup.extend(quote! {
                    let #links = #link_query;
                    #rt::ProjectionRoot::check_input(&#links)?;
                });
                batches.push(quote! {
                    .prefetch_many(#relation, &#links, #projection)
                });
            } else if let Some(Through::Fields {
                model,
                parent,
                child,
            }) = &opts.through
            {
                let links = format_ident!("__nuages_links_{i}");
                let link_query = query(&rt, model, &opts.links);
                setup.extend(quote! {
                    let #links: #rt::QuerySet<#model> = #link_query;
                    #rt::ProjectionRoot::check_input(&#links)?;
                });
                batches.push(quote! {
                    .prefetch_through(
                        &#links, <#model as #rt::Model>::cols().#parent,
                        <#model as #rt::Model>::cols().#child, #projection
                    )
                });
            } else {
                let via = opts.via.as_ref().expect("checked collection");
                batches.push(quote! {
                    .prefetch(#child_columns.#via, #projection)
                });
            }
            fetched.push(binding.clone());
            outputs.push(quote!(#output: #binding));
        }
    }
    if columns.is_empty() {
        return Err(Error::new_spanned(
            name,
            "select at least one column on the source model",
        ));
    }
    let columns = tuple(&columns);
    let mut pattern = tuple(&bindings);
    for binding in joined.iter().chain(&fetched) {
        pattern = quote!((#pattern, #binding));
    }
    let load = if fetched.is_empty() {
        quote!(.__window(__nuages_tx, __nuages_window).await?)
    } else {
        quote!(
            .__load_window(__nuages_tx, __nuages_window).await?
            .__check_cardinality(__nuages_require_one)?
            #(#batches .await?)* .into_page()
        )
    };
    let mut out = Tokens::new();
    // Starting at the result type is meaningful only if its declaration
    // identifies a single source. Shared results still work with select().
    if let [model] = models.as_slice() {
        out.extend(quote! { impl #rt::QueryView<#model> for #name {} });
    }
    for model in models {
        let parent = quote!(let __nuages_parent = <#model as #rt::Model>::cols(););
        let build = quote!(|#pattern| Self { #(#outputs,)* });
        if fetched.is_empty() {
            out.extend(quote! {
                impl #rt::BatchResult<#model> for #name {
                    // The loader validates this exact plan. Rebuilding the
                    // separate count plan here would call each factory twice.
                    fn __check_input(_: &#rt::QuerySet<#model>, _: &mut #rt::Transaction)
                        -> #rt::Result<()> {
                        ::core::result::Result::Ok(())
                    }

                    fn __plan(__nuages_root: #rt::ProjectionRoot<'_, #model>)
                        -> #rt::Result<#rt::JoinedQuery<'_, #model, Self>> {
                        #parent
                        #setup
                        let plan = __nuages_root.project(#columns)? #joins;
                        ::core::result::Result::Ok(plan.__map(move #build))
                    }
                }
            });
        }
        let body = if joined.is_empty() && fetched.is_empty() {
            out.extend(quote! {
                impl #rt::FlatProjection<#model> for #name {
                    fn __fields() -> #rt::ProjectionFields<#model, Self, impl #rt::Selection<#model>> {
                        #parent
                        #rt::ProjectionFields::<#model, Self, _>::new(#columns, #build)
                    }
                }
            });
            quote! {
                let fields = <Self as #rt::FlatProjection<#model>>::__fields();
                let rows = __nuages_query.project(fields.columns) #load;
                ::core::result::Result::Ok(rows.map(fields.build))
            }
        } else if fetched.is_empty() {
            quote! {
                <Self as #rt::BatchResult<#model>>::__joined(__nuages_query)?
                    .__window(__nuages_tx, __nuages_window).await
            }
        } else {
            let start = (!joined.is_empty()).then(|| quote!(.__joined()?));
            quote! {
                #parent
                #setup
                let rows = __nuages_query.project(#columns) #start #joins #load;
                ::core::result::Result::Ok(rows.map(#build))
            }
        };
        let keyed = if joined.is_empty() && fetched.is_empty() {
            quote! {
                <Self as #rt::FlatProjection<#model>>::__flat_keys(
                    __nuages_query, __nuages_tx, __nuages_ids,
                ).await
            }
        } else if fetched.is_empty() {
            quote! {
                let rows = <Self as #rt::BatchResult<#model>>::__joined(__nuages_query)?
                    .__keys(__nuages_tx, __nuages_ids).await?;
                ::core::result::Result::Ok(rows.__into_slots())
            }
        } else {
            quote! {
                #parent
                #setup
                let rows = __nuages_query.project(#columns).__joined()? #joins
                    .__keys(__nuages_tx, __nuages_ids).await?
                    #(#batches .await?)*;
                ::core::result::Result::Ok(rows.__into_slots().into_iter()
                    .map(|slot| slot.map(#build)).collect())
            }
        };
        out.extend(quote! {
            impl #rt::KeyedProjection<#model> for #name {
                async fn __by_keys(
                    __nuages_query: &#rt::QuerySet<#model>, __nuages_tx: &mut #rt::Transaction,
                    __nuages_ids: &[<#model as #rt::Model>::Id],
                ) -> #rt::Result<::std::vec::Vec<::core::option::Option<Self>>> {
                    #keyed
                }
            }

            impl #rt::FromQuery<#model> for #name {
                fn __validate(
                    __nuages_query: &#rt::QuerySet<#model>, __nuages_tx: &mut #rt::Transaction,
                ) -> #rt::Result<()> {
                    #parent
                    #setup
                    __nuages_query.project(#columns).__joined()? #joins
                        .__check_batches(__nuages_tx)? #(#batches ?)*;
                    ::core::result::Result::Ok(())
                }

                async fn __page(
                    __nuages_query: &#rt::QuerySet<#model>, __nuages_tx: &mut #rt::Transaction,
                    __nuages_window: #rt::ProjectionWindow, __nuages_require_one: bool,
                ) -> #rt::Result<#rt::Page<Self>> {
                    #body
                }
            }
        });
    }
    Ok(out)
}
