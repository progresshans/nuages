
## Try the HTML application

Open [Notes](http://127.0.0.1:8000/notes/), sign up and sign in.
Add a [new note](http://127.0.0.1:8000/notes/new/) with a title and content.
Follow the title to view the note and edit it. A second account sees a
separate list. The [JSON list](http://127.0.0.1:8000/api/notes/) uses the
same session and policy.

This starter uses server-rendered HTML. It requires no frontend build.

## Add a staff editor

The optional [registration hook](src/admin.rs) runs once when assembling the app.
For an independent model named Tag in models.rs, add
`_admin.register::<crate::models::Tag>();` in that hook. Add
`.admin_site("/admin/")` in lib.rs for a directory and permission management.
Review and apply changes to storage, then grant individual staff permissions.
Keep private Note on its owner-protected resource. An independent editor
cannot be installed over that protection.
