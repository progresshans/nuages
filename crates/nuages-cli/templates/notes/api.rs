pub fn app() -> App {
    App::new("Notes")
        .api_only()
        .accounts(Accounts::username().signup().password_confirmation())
        .mount(notes())
}
