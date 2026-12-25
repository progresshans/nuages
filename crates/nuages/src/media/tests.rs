use std::io::{Cursor, Write};

use image::{
    ColorType, ImageDecoder, ImageEncoder, RgbImage, Rgba, RgbaImage,
    codecs::{
        jpeg::{JpegDecoder, JpegEncoder},
        png::PngEncoder,
    },
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tempfile::TempDir;

use super::*;

fn png() -> Vec<u8> {
    let pixels = RgbaImage::from_pixel(6, 2, Rgba([35, 64, 91, 120]));
    let mut bytes = vec![];
    PngEncoder::new(&mut bytes)
        .write_image(pixels.as_raw(), 6, 2, ColorType::Rgba8.into())
        .unwrap();
    bytes
}

fn jpeg() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new(&mut bytes);
    // Little-endian TIFF, one orientation entry (6 = rotate clockwise).
    let exif = vec![
        73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ];
    encoder.set_exif_metadata(exif).unwrap();
    encoder.encode_image(&RgbImage::new(4, 2)).unwrap();
    bytes
}

fn upload(bytes: &[u8]) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new()?;
    file.write_all(bytes)?;
    Ok(file)
}

#[test]
fn static_formats_preserve_alpha_and_orientation_but_not_exif() -> Result<()> {
    let options = ImageOptions {
        display_edge: 8,
        thumb_edge: 3,
        ..Default::default()
    };
    let [display, thumb] = transform::transform(upload(&png())?, &options)?;
    assert_eq!(
        (display.mime, display.width, display.height),
        ("image/png", 6, 2)
    );
    assert_eq!((thumb.width, thumb.height), (3, 1));
    let image = image::load_from_memory(&thumb.bytes).unwrap();
    assert_eq!(image.to_rgba8().get_pixel(0, 0)[3], 120);

    let [display, _] = transform::transform(upload(&jpeg())?, &options)?;
    assert_eq!(
        (display.mime, display.width, display.height),
        ("image/jpeg", 2, 4)
    );
    let mut decoder = JpegDecoder::new(Cursor::new(display.bytes)).unwrap();
    assert!(decoder.exif_metadata().unwrap().is_none());
    Ok(())
}

#[test]
fn malformed_animated_and_over_budget_uploads_are_rejected() -> Result<()> {
    let opts = ImageOptions::default();
    let bytes = png();
    let parse = |data: &[u8], options: &ImageOptions| transform::transform(upload(data)?, options);
    assert!(matches!(
        parse(b"<svg/>", &opts),
        Err(Error::UnsupportedMedia)
    ));
    assert!(matches!(
        parse(&bytes[..bytes.len() - 1], &opts),
        Err(Error::Validation(_))
    ));
    // Insert the APNG animation-control chunk immediately after IHDR. The
    // decoder must reject the stream before considering its first frame.
    let mut animated = bytes.clone();
    animated.splice(
        33..33,
        [
            0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 0, 180, 45, 233, 160,
        ],
    );
    assert!(matches!(
        parse(&animated, &opts),
        Err(Error::UnsupportedMedia)
    ));
    let small = ImageOptions {
        max_upload_bytes: bytes.len() - 1,
        ..opts.clone()
    };
    assert!(matches!(parse(&bytes, &small), Err(Error::BodyLimit)));
    for constrained in [
        ImageOptions {
            max_width: 5,
            ..opts.clone()
        },
        ImageOptions {
            max_height: 1,
            ..opts.clone()
        },
        ImageOptions {
            max_pixels: 11,
            ..opts.clone()
        },
        ImageOptions {
            max_decoded_bytes: 47,
            ..opts.clone()
        },
        ImageOptions {
            max_output_bytes: 8,
            ..opts.clone()
        },
    ] {
        assert!(matches!(
            parse(&bytes, &constrained),
            Err(Error::Validation(_))
        ));
    }
    Ok(())
}

async fn open_media(dir: &TempDir) -> Result<Media> {
    let opts = SqliteConnectOptions::new()
        .filename(dir.path().join("board.db"))
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(opts)
        .await?;
    Media::new(
        pool.into(),
        dir.path().join("media"),
        ImageOptions::default(),
    )
}

async fn fixture() -> Result<(TempDir, Media)> {
    let dir = tempfile::tempdir()?;
    let media = open_media(&dir).await?;
    sqlx::raw_sql(SCHEMA).execute(media.pool.sqlite()).await?;
    Ok((dir, media))
}

async fn paths(media: &Media, id: &str) -> Result<Vec<PathBuf>> {
    let keys: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT storage_key FROM nuages_variant WHERE file_id = ? ORDER BY role",
    )
    .bind(id)
    .fetch_all(media.pool.sqlite())
    .await?;
    Ok(keys
        .into_iter()
        .map(|key| {
            let object = object_store::path::Path::from(hex::encode(key));
            media.store.path_to_filesystem(&object).unwrap()
        })
        .collect())
}

#[tokio::test]
async fn replacement_retirement_and_rollback_are_atomic_with_the_caller() -> Result<()> {
    let (_dir, media) = fixture().await?;
    let article = ObjectId::Integer(Key::new(7)?);
    let old = media.stage(upload(&png())?).await?;
    assert!(matches!(
        media.read(&old.id, "thumb").await,
        Err(Error::NotFound)
    ));
    let mut tx = media.pool.begin_write().await?;
    media.attach(&mut tx, "articles", article, &old).await?;
    tx.commit().await?;
    let old_paths = paths(&media, &old.id).await?;
    assert_eq!(old_paths.len(), 2);
    assert_eq!(media.read(&old.id, "display").await?.1, "image/png");
    assert!(matches!(
        media.read(&old.id, "../display").await,
        Err(Error::NotFound)
    ));
    media.abort(&old).await?;
    assert_eq!(media.cleanup().await?, 0);

    let lost = media.stage(upload(&jpeg())?).await?;
    let mut tx = media.pool.begin_write().await?;
    media.attach(&mut tx, "articles", article, &lost).await?;
    tx.rollback().await?;
    media.abort(&lost).await?;
    assert_eq!(media.cleanup().await?, 1);
    assert_eq!(media.read(&old.id, "thumb").await?.1, "image/png");
    assert!(old_paths.iter().all(|p| p.is_file()));

    let new = media.stage(upload(&jpeg())?).await?;
    let mut tx = media.pool.begin_write().await?;
    media.attach(&mut tx, "articles", article, &new).await?;
    assert_eq!(
        media.current(&mut tx, "articles", article).await?.as_ref(),
        Some(&new.id)
    );
    assert_eq!(
        media
            .current_many(&mut tx, "articles", &["1".parse()?, article, "9".parse()?])
            .await?,
        HashMap::from([(article, new.id.clone())])
    );
    assert!(
        media
            .current_many(&mut tx, "other", &[article])
            .await?
            .is_empty()
    );
    tx.commit().await?;
    assert!(matches!(
        media.read(&old.id, "display").await,
        Err(Error::NotFound)
    ));
    assert!(old_paths.iter().all(|p| p.is_file()));
    let (a, b) = tokio::join!(media.cleanup(), media.cleanup());
    assert_eq!(a? + b?, 1);
    assert!(old_paths.iter().all(|p| !p.exists()));
    assert_eq!(media.read(&new.id, "thumb").await?.1, "image/jpeg");

    let mut tx = media.pool.begin_write().await?;
    assert!(media.detach(&mut tx, "articles", article).await?);
    assert!(!media.detach(&mut tx, "articles", article).await?);
    tx.commit().await?;
    assert_eq!(media.cleanup().await?, 1);
    assert_eq!(media.cleanup().await?, 0);
    assert!(matches!(
        media.read(&new.id, "display").await,
        Err(Error::NotFound)
    ));
    Ok(())
}

#[tokio::test]
async fn uuid_links_share_the_transaction_and_never_alias_integer_owners() -> Result<()> {
    let (_dir, media) = fixture().await?;
    sqlx::raw_sql(crate::effects::UUID_SCHEMA)
        .execute(media.pool.sqlite())
        .await?;
    let integer = "1".parse::<ObjectId>()?;
    let uuid = "e96f4445-0bc1-4a19-921c-23dab46d892e".parse::<ObjectId>()?;
    let missing = "e96f4445-0bc1-4a19-921c-23dab46d892f".parse::<ObjectId>()?;
    let first = media.stage(upload(&png())?).await?;
    let second = media.stage(upload(&jpeg())?).await?;
    let mut tx = media.pool.begin_write().await?;
    media.attach(&mut tx, "items", uuid, &second).await?;
    tx.rollback().await?;

    let mut tx = media.pool.begin_write().await?;
    assert!(target::lookup(&mut tx, uuid).await?.is_none());
    assert!(!media.detach(&mut tx, "items", missing).await?);
    media.attach(&mut tx, "items", integer, &first).await?;
    media.attach(&mut tx, "items", uuid, &second).await?;
    let links = media
        .current_many(&mut tx, "items", &[uuid, integer, missing])
        .await?;
    assert_eq!(
        links,
        HashMap::from([(integer, first.id.clone()), (uuid, second.id.clone())])
    );
    assert!(media.current(&mut tx, "other", uuid).await?.is_none());
    assert!(target::lookup(&mut tx, missing).await?.is_none());
    assert!(media.detach(&mut tx, "items", uuid).await?);
    assert!(media.current(&mut tx, "items", uuid).await?.is_none());
    assert!(target::lookup(&mut tx, uuid).await?.is_some());
    tx.commit().await?;
    assert_eq!(media.cleanup().await?, 1);
    assert_eq!(media.read(&first.id, "thumb").await?.1, "image/png");
    Ok(())
}

#[tokio::test]
async fn interrupted_upload_is_reconciled_without_deleting_foreign_files() -> Result<()> {
    let (_dir, media) = fixture().await?;
    let stage = media.stage(upload(&png())?).await?;
    let paths = paths(&media, &stage.id).await?;
    // Simulate an interrupted process with only one durable representation.
    std::fs::remove_file(&paths[1])?;
    sqlx::query("UPDATE nuages_media SET status = 'writing' WHERE id = ?")
        .bind(&stage.id)
        .execute(media.pool.sqlite())
        .await?;
    assert_eq!(media.cleanup().await?, 0);
    sqlx::query("UPDATE nuages_media SET expires_at = unixepoch() WHERE id = ?")
        .bind(&stage.id)
        .execute(media.pool.sqlite())
        .await?;
    let foreign = paths[0].with_file_name("foreign");
    std::fs::write(&foreign, b"untracked")?;
    let content = std::fs::read(&paths[0])?;
    std::fs::write(&paths[0], b"externally changed")?;
    let metrics = media.pool.metrics();
    let previous = metrics.cleanup_snapshot();
    assert!(matches!(media.cleanup().await, Err(Error::Unavailable)));
    assert_eq!(metrics.cleanup_snapshot().failures - previous.failures, 1);
    assert_eq!(std::fs::read(&paths[0])?, b"externally changed");
    std::fs::write(&paths[0], content)?;
    assert_eq!(media.cleanup().await?, 1);
    assert!(!paths[0].exists());
    assert_eq!(std::fs::read(foreign)?, b"untracked");
    Ok(())
}

#[tokio::test]
async fn restart_recovers_only_the_reserved_unpublished_paths() -> Result<()> {
    let (dir, media) = fixture().await?;
    let linked = media.stage(upload(&png())?).await?;
    let mut tx = media.pool.begin_write().await?;
    media
        .attach(&mut tx, "articles", "7".parse()?, &linked)
        .await?;
    tx.commit().await?;

    let variants = transform::transform(upload(&jpeg())?, &media.options)?;
    let (stage, keys) = media.reserve(&variants).await?;
    let final_paths = paths(&media, &stage.id).await?;
    let pending = keys.map(|key| {
        media
            .store
            .path_to_filesystem(&storage::pending(&key))
            .unwrap()
    });

    // Simulate a stop immediately after the first variant was published,
    // before the store unlinks the temporary name. The next write is partial.
    let bytes = &variants[0].bytes;
    let mut complete = storage::start_write(&pending[0], &keys[0], bytes.len() as u64)?;
    complete.write_all(bytes)?;
    complete.set_len(bytes.len() as u64)?;
    complete.sync_all()?;
    drop(complete);
    std::fs::hard_link(&pending[0], &final_paths[0])?;
    let bytes = &variants[1].bytes;
    let mut partial = storage::start_write(&pending[1], &keys[1], bytes.len() as u64)?;
    partial.write_all(&bytes[..8])?;
    partial.sync_all()?;
    drop(partial);

    let foreign = final_paths[0].with_file_name(format!("{}#1", hex::encode(keys[0])));
    std::fs::write(&foreign, b"untracked")?;
    assert_eq!(media.cleanup().await?, 0);
    sqlx::query("UPDATE nuages_media SET expires_at=0 WHERE id=?")
        .bind(&stage.id)
        .execute(media.pool.sqlite())
        .await?;
    media.pool.close().await;
    drop(media);

    let reopened = open_media(&dir).await?;
    assert_eq!(reopened.cleanup().await?, 1);
    assert_eq!(reopened.cleanup().await?, 0);
    assert!(pending.iter().chain(&final_paths).all(|p| !p.exists()));
    assert_eq!(std::fs::read(&foreign)?, b"untracked");
    assert_eq!(reopened.read(&linked.id, "display").await?.1, "image/png");
    Ok(())
}

#[tokio::test]
async fn recovery_preserves_locked_and_unrecognized_entries() -> Result<()> {
    let (_dir, media) = fixture().await?;
    let variants = transform::transform(upload(&png())?, &media.options)?;
    let (stage, keys) = media.reserve(&variants).await?;
    let path = media
        .store
        .path_to_filesystem(&storage::pending(&keys[0]))
        .unwrap();
    let size = variants[0].bytes.len();
    let active = storage::start_write(&path, &keys[0], size as u64)?;
    sqlx::query("UPDATE nuages_media SET expires_at=0 WHERE id=?")
        .bind(&stage.id)
        .execute(media.pool.sqlite())
        .await?;
    assert!(matches!(media.cleanup().await, Err(Error::Unavailable)));
    assert!(path.is_file());
    drop(active);

    // Replacing a reserved name does not make another file Nuages-owned.
    let foreign = vec![7; size + 32];
    std::fs::write(&path, &foreign)?;
    assert!(matches!(media.cleanup().await, Err(Error::Unavailable)));
    assert_eq!(std::fs::read(&path)?, foreign);
    std::fs::remove_file(&path)?;
    std::fs::create_dir(&path)?;
    assert!(matches!(media.cleanup().await, Err(Error::Unavailable)));
    assert!(path.is_dir());
    std::fs::remove_dir(&path)?;
    #[cfg(unix)]
    {
        let target = path.with_file_name("foreign-image");
        std::fs::write(&target, &variants[0].bytes)?;
        std::os::unix::fs::symlink(&target, &path)?;
        assert!(matches!(media.cleanup().await, Err(Error::Unavailable)));
        assert!(path.is_symlink());
        assert_eq!(std::fs::read(&target)?, variants[0].bytes);
        std::fs::remove_file(&path)?;
    }
    assert_eq!(media.cleanup().await?, 1);
    Ok(())
}
