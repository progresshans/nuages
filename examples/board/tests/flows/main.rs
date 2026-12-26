// One integration binary for related scenarios. Select cases by module name.
mod accounts;
mod contract;
mod covers;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod discussion;
mod html;
mod policy;
#[cfg(all(feature = "html", feature = "images"))]
mod portability;
mod reuse;
