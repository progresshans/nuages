//! Immutable, explicitly registered bytes. A namespace shares one digest so
//! relative imports in a stylesheet or JS module resolve to the same release.
use std::{collections::BTreeMap, sync::Arc};

use axum::http::Method;
use sha2::{Digest, Sha256};

use crate::{
    Error, Result, ui,
    web::{BodyKind, Endpoint, Format, Response, VersionedAsset},
};

const CSS: &str = "nuages/nuages.css";

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod collect;

struct Asset {
    url: String,
    bytes: &'static [u8],
}

#[derive(Clone, Default)]
pub(crate) struct Assets(Arc<BTreeMap<String, Asset>>);

impl Assets {
    pub fn collect(&self, root: &std::path::Path, directory: &str) -> Result<usize> {
        if self.0.is_empty() {
            return Err(Error::Invalid("collectstatic requires an HTML application"));
        }
        if !portable(directory) || directory.starts_with('-') {
            return Err(Error::Invalid(
                "collectstatic expects a new directory name directly under the project root",
            ));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            collect::publish(self, root, directory)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = root;
            Err(Error::Invalid(
                "collectstatic cannot guarantee atomic no-replace publication on this platform",
            ))
        }
    }

    pub fn new(entries: Vec<(String, String, &'static [u8])>) -> Result<Self> {
        let mut names = Names::default();
        let mut groups = BTreeMap::<String, BTreeMap<String, &'static [u8]>>::new();
        for (namespace, path, bytes) in entries {
            if !ui::valid_namespace(&namespace) {
                return Err(Error::Schema("invalid or reserved asset namespace".into()));
            }
            names.register(&namespace, &path)?;
            groups.entry(namespace).or_default().insert(path, bytes);
        }
        let mut assets = BTreeMap::new();
        assets.insert(
            CSS.into(),
            Asset {
                url: "/static/nuages.css".into(),
                bytes: ui::CSS,
            },
        );
        for (namespace, files) in groups {
            let mut hash = Sha256::new();
            for (path, bytes) in &files {
                hash.update((path.len() as u64).to_be_bytes());
                hash.update(path.as_bytes());
                hash.update((bytes.len() as u64).to_be_bytes());
                hash.update(bytes);
            }
            let version = hex::encode(hash.finalize());
            for (path, bytes) in files {
                let url = format!("/static/{namespace}/{version}/{path}");
                assets.insert(format!("{namespace}/{path}"), Asset { url, bytes });
            }
        }
        Ok(Self(Arc::new(assets)))
    }

    pub fn url(&self, name: &str) -> Result<String> {
        self.0
            .get(name)
            .map(|a| a.url.clone())
            .ok_or(Error::NotFound)
    }

    pub fn install(&self, routes: &mut Vec<Endpoint>) {
        for (name, asset) in &*self.0 {
            let versioned = name != CSS;
            let route = if versioned {
                format!("asset.{name}")
            } else {
                "nuages_css".into()
            };
            let mime = content_type(name);
            let bytes = asset.bytes;
            routes.push(Endpoint::new(
                route,
                Method::GET,
                &asset.url,
                Format::Static,
                BodyKind::Empty,
                None,
                move |_| async move {
                    let mut response = Response::bytes(bytes, mime);
                    if versioned {
                        response.0.extensions_mut().insert(VersionedAsset);
                    }
                    Ok(response)
                },
            ));
        }
    }
}

/// Reject collisions before serving or writing anything. File and directory
/// components share a case-insensitive namespace on common target systems.
#[derive(Default)]
struct Names(BTreeMap<String, (String, bool)>);

impl Names {
    fn register(&mut self, namespace: &str, path: &str) -> Result<()> {
        let name = format!("{namespace}/{path}");
        let mut parts = name.split('/').peekable();
        let mut prefix = String::new();
        while let Some(part) = parts.next() {
            if !portable(part) {
                return Err(Error::Schema("invalid public asset path".into()));
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            let dir = parts.peek().is_some();
            let key = prefix.to_ascii_lowercase();
            if let Some((prior, was_dir)) = self.0.get(&key) {
                if !dir || !*was_dir || *prior != prefix {
                    return Err(Error::Schema(format!("conflicting public asset {name}")));
                }
            } else {
                self.0.insert(key, (prefix.clone(), dir));
            }
        }
        Ok(())
    }
}

fn portable(part: &str) -> bool {
    if part.is_empty()
        || part.len() > 255
        || part.starts_with('.')
        || part.ends_with('.')
        || !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return false;
    }
    let base = part
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    !matches!(base.as_str(), "con" | "prn" | "aux" | "nul")
        && !matches!(
            base.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
}

fn content_type(name: &str) -> &'static str {
    let extension = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match extension.as_deref() {
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}
