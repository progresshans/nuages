fn main() -> nuages::Result<()> {
    #[cfg(feature = "report-cache")]
    let app = supply::cached_app(nuages::Cache::memory("supply-dev", 128)?);
    #[cfg(not(feature = "report-cache"))]
    let app = supply::app();
    app.run()
}
