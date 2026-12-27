//! Construct just the active scenario in a separate frame. The surrounding
//! test keeps a pointer instead of space for its largest child. The same
//! Tokio runtime, database, application and concurrent operations stay live.
#[inline(never)]
pub(crate) fn phase<F: Future>(start: impl FnOnce() -> F) -> std::pin::Pin<Box<F>> {
    Box::pin(start())
}
