use cloud::data::{Column, Entity, Key, Model, Ref};
use nuages as cloud;

mod catalog {
    use super::*;

    #[derive(Model)]
    #[model(name = "catalog.Folder", table = "catalog_folder", crate = "cloud")]
    #[schema(fields(id, title))]
    pub struct Folder {
        id: Key<Self>,
        title: String,
        #[column(on_delete = Restrict)]
        parent: Option<Ref<Self>>,
        #[column(private)]
        internal: bool,
    }
}

#[test]
fn named_columns_share_typed_handles_without_changing_exposure() {
    use catalog::Folder;
    let f = Folder::cols();
    assert!(std::ptr::eq(f, Folder::cols()));
    let _: Column<Folder, Key<Folder>> = f.id;
    let _: Column<Folder, Option<Ref<Folder>>> = f.parent;
    assert_eq!(f.parent.field(), Folder::PARENT.field());
    assert_eq!(f.parent.field().column, "parent_id");
    assert_eq!(f.internal.field(), Folder::INTERNAL.field());
    assert!(!f.internal.field().readable);
    assert_eq!(Folder::COLUMNS, &["id", "title"]);
    let _ = Folder::query()
        .filter(f.parent.is_null() & Folder::TITLE.contains("design"))
        .order_by(f.title.asc());
}

#[derive(Model)]
#[model(name = "catalog.Grid", table = "catalog_grid", crate = "cloud")]
struct Grid {
    id: Key<Self>,
    cols: i64,
}

impl Grid {
    fn cols() -> usize {
        12
    }
}

#[test]
fn existing_application_methods_and_fields_can_share_the_name() {
    assert_eq!(Grid::cols(), 12);
    let g = <Grid as Model>::cols();
    assert_eq!(g.cols.field(), Grid::COLS.field());
}
