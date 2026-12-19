// One integration binary for related scenarios. Select cases by module name.
mod accounts;
mod contract;
mod covers;
mod html;
mod policy;
#[cfg(all(feature = "html", feature = "images"))]
mod portability;
mod reuse;
