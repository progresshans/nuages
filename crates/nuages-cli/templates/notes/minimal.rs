pub fn app() -> App {
    App::new("Notes")
        .accounts(Accounts::username().signup().password_confirmation())
        .mount(notes().pages("/notes/"))
}
