
## Try the JSON API

The server has no HTML routes. Visit [OpenAPI](http://127.0.0.1:8000/openapi.json)
for the request and response schemas. This optional Python 3 example uses
the standard library to exercise a fresh local server.

```python
from getpass import getpass
from urllib.request import HTTPCookieProcessor, Request, build_opener
import json

base = "http://127.0.0.1:8000"
browser = build_opener(HTTPCookieProcessor())

def read(path):
    with browser.open(base + path) as response:
        return json.load(response)

def submit(path, data, method="POST"):
    headers = {"Content-Type": "application/json", "Origin": base,
               "X-CSRF-Token": read("/api/session/")["csrf"]}
    request = Request(base + path, json.dumps(data).encode(), headers, method=method)
    with browser.open(request) as response:
        return json.load(response)

user = {"username": "writer", "password": getpass("Local password (15+ characters) ")}
submit("/api/auth/signup/", {**user, "password_confirm": user["password"]})
submit("/api/auth/login/", user)
note = submit("/api/notes/", {"title": "First", "content": "Hello"})
submit(f"/api/notes/{note['id']}/", {"version": note["version"], "title": "Edited"}, "PATCH")
print(read("/api/notes/"))
```

For an existing account, skip the signup call. Writes need the browser's
session cookie, matching origin and a fresh CSRF value after login.
A stale version returns 409. Read the latest detail before deciding which
changes to keep.
