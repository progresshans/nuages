//! Drive the real router without collecting its body into TestResponse.
//! An eager producer emits one reusable-sized part at a time, including
//! when the application would otherwise read ahead to the final boundary.
use super::{Body, Bytes, Client, Request, ServiceExt, header, to_bytes};
use crate::prelude::*;
use futures_util::stream;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io, time::Instant};

const MIB: usize = 1024 * 1024;
const FILE_SIZE: usize = 4 * MIB;
const BODY: &str = "multipart/form-data; boundary=nuages-transfer";
const RESOURCE: &str = "office.binders";
const FILES: &str = "/api/binders/1/files/";

#[derive(Model)]
#[model(name="office.Binder",table="office_binder",audit=Required)]
#[schema(fields(id, title, version))]
struct Binder {
    id: Key<Self>,
    title: String,
    version: Revision,
}

impl Policy for Binder {
    const STAFF_PERMISSIONS: bool = true;
}

fn configured(memory: usize) -> App {
    App::new("Transfer")
        .accounts(Accounts::username())
        .connections(1)
        .file_storage(
            FileStorage::local()
                .max_concurrent(1)
                .memory_threshold_bytes(memory),
        )
        .mount(
            Resource::<Binder>::new()
                .name(RESOURCE)
                .api("/api/binders/")
                .attachment(
                    Attachment::new("documents", 2, FILE_SIZE, |_, actor| actor.is_some())
                        .validate_reader(|_, reader| {
                            // Only consume the first byte. Publishing must start at byte zero.
                            let mut first = [0; 1];
                            reader.read_exact(&mut first)?;
                            if !matches!(first[0], b'A' | b'B') {
                                return Err(Error::UnsupportedMedia);
                            }
                            Ok(())
                        }),
                ),
        )
}

fn multipart(complete: bool) -> Body {
    let version = Bytes::from_static(
        b"--nuages-transfer\r\nContent-Disposition: form-data; name=\"version\"\r\n\r\n1",
    );
    let documents = [b'A', b'B'].into_iter().flat_map(|value| {
        let header = Bytes::from(format!(
            "\r\n--nuages-transfer\r\nContent-Disposition: form-data; name=\"documents\"; filename=\"{}.bin\"\r\n\r\n",
            value as char
        ));
        std::iter::once(header).chain((0..FILE_SIZE / 16384).map(move |_| Bytes::from(vec![value; 16384])))
    });
    let tail = complete.then_some(Bytes::from_static(b"\r\n--nuages-transfer--\r\n"));
    Body::from_stream(stream::iter(
        std::iter::once(version)
            .chain(documents)
            .chain(tail)
            .map(Ok::<_, io::Error>),
    ))
}

async fn request(
    client: &mut Client,
    path: &str,
    upload: Option<Body>,
) -> Result<axum::response::Response> {
    let token = client.csrf().await?;
    let jar = client
        .cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    let mut request = Request::builder()
        .uri(path)
        .header(header::HOST, "127.0.0.1:8000")
        .header(header::COOKIE, jar);
    if upload.is_some() {
        request = request
            .method("POST")
            .header(header::ORIGIN, &client.origin)
            .header(header::CONTENT_TYPE, BODY)
            .header("x-csrf-token", token);
    }
    let request = request.body(upload.unwrap_or_else(Body::empty)).unwrap();
    Ok(client.router.clone().oneshot(request).await.unwrap())
}

async fn retention(app: &crate::Application) -> Result<(usize, u128)> {
    let request = Request::builder()
        .method("POST")
        .uri(FILES)
        .header(header::CONTENT_TYPE, BODY)
        .body(multipart(true))
        .unwrap();
    let start = Instant::now();
    let (_, parts) = app.state.files()?.receive(request, RESOURCE, false).await?;
    let elapsed = start.elapsed().as_micros();
    assert_eq!(parts.records.len(), 2);
    assert!(
        parts
            .records
            .iter()
            .all(|file| file.size == FILE_SIZE as i64)
    );
    Ok((parts.data.iter().map(|part| part.resident()).sum(), elapsed))
}

#[tokio::test]
async fn large_documents_bound_buffering_release_disconnected_streams_and_survive_restart()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let buffered = configured(usize::MAX).project(root.path())?;
    buffered.migrations().make()?;
    buffered.migration_command("apply").await?;
    let original = buffered.start().await?;
    let (before, buffered_us) = retention(&original).await?;
    assert!(before >= 2 * FILE_SIZE);
    original.close().await;

    let limit = 128 * 1024;
    let project = configured(limit).project(root.path())?;
    let app = project.start().await?;
    let (after, spooled_us) = retention(&app).await?;
    assert!(after <= limit, "retained {after}");
    let editor = app.test_staff::<Binder>("editor", &Permission::ALL).await?;
    let account = editor.id();
    let mut client = editor.login().await?;
    client
        .post_json("/api/binders/", json!({"title":"Large"}))
        .await?
        .expect_status(201);

    // A truncated multipart consumes neither a revision nor a storage key.
    let interrupted = request(&mut client, FILES, Some(multipart(false))).await?;
    assert_eq!(interrupted.status().as_u16(), 400);
    assert_eq!(
        client.get(FILES).await?.json()?,
        json!({"version":1,"files":[]})
    );
    assert_eq!(
        root.path().join(".local/files/objects").read_dir()?.count(),
        0
    );

    let start = Instant::now();
    let uploaded = request(&mut client, FILES, Some(multipart(true))).await?;
    assert_eq!(uploaded.status().as_u16(), 200);
    let saved: Value =
        serde_json::from_slice(&to_bytes(uploaded.into_body(), 65536).await.unwrap())?;
    let upload_us = start.elapsed().as_micros();
    assert_eq!(saved["version"], 2);
    let first = &saved["files"][0];
    let path = first["url"].as_str().unwrap();
    let id = first["id"].as_str().unwrap();
    let reference = AttachmentRef {
        resource: RESOURCE,
        owner: "1",
        version: 2,
        slot: "documents",
        organization: None,
    };

    let response = request(&mut client, path, None).await?;
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(
        response.headers()[header::CONTENT_LENGTH],
        FILE_SIZE.to_string()
    );
    let mut body = response.into_body();
    let head = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert!(head.len() < FILE_SIZE && head.iter().all(|b| *b == b'A'));
    // The transfer slot is busy, but the only DB connection is free.
    client.get(FILES).await?.expect_status(200);
    assert!(matches!(
        app.attachment_stream_for(account, reference, id).await,
        Err(Error::Unavailable)
    ));
    drop(body);
    let start = Instant::now();
    let collected = app.attachment_for(account, reference, id).await?;
    let collected_us = start.elapsed().as_micros();
    assert_eq!(collected.bytes.len(), FILE_SIZE);
    assert!(collected.bytes.iter().all(|b| *b == b'A'));
    let expected = Sha256::digest(&collected.bytes);
    drop(collected);
    app.close().await;

    let start = Instant::now();
    let resumed = project.start().await?;
    let restart_us = start.elapsed().as_micros();
    let start = Instant::now();
    let mut stream = resumed
        .attachment_stream_for(account, reference, id)
        .await?;
    let verify_us = start.elapsed().as_micros();
    let mut digest = Sha256::new();
    let mut total = 0;
    let mut peak = 0;
    while let Some(bytes) = stream.next_chunk().await? {
        total += bytes.len();
        peak = peak.max(bytes.len());
        digest.update(bytes);
    }
    let stream_us = start.elapsed().as_micros();
    assert_eq!(digest.finalize(), expected);
    assert_eq!(total, FILE_SIZE);
    assert!(peak <= limit);
    assert_eq!(resumed.cleanup().await?, 0);
    assert_eq!(resumed.audit(RESOURCE, 1).await?.len(), 2);
    resumed.close().await;
    println!(
        "NUAGES_FILES_TRANSFER input_bytes={} retained_buffer_bytes={before} retained_spill_bytes={after} threshold={limit} receive_buffer_us={buffered_us} receive_spill_us={spooled_us} router_upload_us={upload_us} collected_bytes={FILE_SIZE} largest_chunk_bytes={peak} collect_us={collected_us} verify_us={verify_us} stream_total_us={stream_us} restart_us={restart_us}",
        2 * FILE_SIZE
    );
    Ok(())
}
