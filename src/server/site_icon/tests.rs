use super::*;
use image::{ImageFormat, Rgba, RgbaImage};

fn png(image: RgbaImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    bytes
}

#[test]
fn normalizes_center_crop_with_transparency() {
    let image = RgbaImage::from_fn(4096, 1, |x, _| {
        if x == 2047 {
            Rgba([24, 81, 127, 128])
        } else {
            Rgba([201, 17, 0, 255])
        }
    });
    let icon = normalize(&png(image)).unwrap();
    let pixels = image::load_from_memory_with_format(&icon, ImageFormat::Png)
        .unwrap()
        .into_rgba8();
    assert_eq!(pixels.dimensions(), (128, 128));
    assert!(pixels
        .pixels()
        .all(|pixel| *pixel == Rgba([24, 81, 127, 128])));
}

#[test]
fn rejects_svg_corrupt_png_and_oversized_raster() {
    let truncated = png(RgbaImage::new(2, 2));
    let oversized = png(RgbaImage::new(16_385, 1));
    for input in [
        b"<svg xmlns='http://www.w3.org/2000/svg'/>".as_slice(),
        &truncated[..24],
        &oversized,
    ] {
        assert!(matches!(
            normalize(input),
            Err(ServerFnError::ServerError { code: 400, .. })
        ));
    }
}

#[tokio::test]
#[ignore = "requires an isolated NYATILAKE_TEST_DATABASE_URL and S3 test bucket via S3_*; run alone"]
async fn concurrent_publications_retire_superseded_objects_and_reset_cleans_up() {
    use crate::server::config::Config;
    use clap::Parser;
    use dioxus::server::axum::body::to_bytes;

    let database = std::env::var("NYATILAKE_TEST_DATABASE_URL").unwrap();
    let mut fixture = AsyncPgConnection::establish(&database).await.unwrap();
    let schema = format!("site_icon_{}", Uuid::new_v4().simple());
    #[expect(
        clippy::disallowed_methods,
        reason = "CREATE SCHEMA takes an identifier, not a bindable value"
    )]
    diesel::sql_query(format!("CREATE SCHEMA {schema}"))
        .execute(&mut fixture)
        .await
        .unwrap();
    let mut database = url::Url::parse(&database).unwrap();
    database
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    db::migrate(database.to_string(), None).await.unwrap();

    let mut conn = AsyncPgConnection::establish(database.as_str())
        .await
        .unwrap();
    let mut concurrent = AsyncPgConnection::establish(database.as_str())
        .await
        .unwrap();
    let mut config = Config::parse_from(["test", "--database-url", database.as_str()]);

    let bucket = config
        .s3_bucket
        .replace(format!("absent-site-icon-{}", Uuid::new_v4().simple()));
    let unavailable = media::attachment_store(&config).unwrap();
    config.s3_bucket = bucket;
    let public_base = config.s3_public_base_url.0.clone();
    let prefix = config.s3_prefix.clone();
    assert!(crate::server::CONFIG.set(config).is_ok());
    db::init_pool(database.as_str(), 2).await.unwrap();
    media::initialize().await.unwrap();
    let storage = media::storage();

    diesel::update(settings::table.find(true))
        .set(settings::guest_content.eq("none"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(site::info_on(&mut conn).await.unwrap().icon_url, None);

    let left = normalize(&png(RgbaImage::from_pixel(2, 2, Rgba([25, 60, 89, 255])))).unwrap();
    let right = normalize(&png(RgbaImage::from_pixel(2, 2, Rgba([32, 66, 64, 255])))).unwrap();
    let (left_info, right_info) = tokio::join!(
        install(&mut conn, storage, left.clone()),
        install(&mut concurrent, storage, right.clone())
    );
    let left_url = left_info.unwrap().icon_url.unwrap();
    let right_url = right_info.unwrap().icon_url.unwrap();
    assert_ne!(left_url, right_url);

    let active = site::info_on(&mut conn).await.unwrap().icon_url.unwrap();
    let replacement = normalize(&png(RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255])))).unwrap();
    assert!(install(&mut conn, &unavailable, replacement).await.is_err());
    assert_eq!(
        site::info_on(&mut conn).await.unwrap().icon_url.as_deref(),
        Some(active.as_str())
    );

    for (url, expected) in [(&left_url, &left), (&right_url, &right)] {
        let version = url.strip_prefix("/site-icon/").unwrap();
        let response = serve(Path(version.to_owned())).await.unwrap();
        if let Some(base) = &public_base {
            assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
            let base = base.as_str().trim_end_matches('/');
            let key = storage_key(version);
            let location = if prefix.is_empty() {
                format!("{base}/{key}")
            } else {
                format!("{base}/{prefix}/{key}")
            };
            assert_eq!(response.headers()[header::LOCATION], location.as_str());
        } else {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], MIME);
            assert_eq!(
                to_bytes(response.into_body(), 256 * 1024)
                    .await
                    .unwrap()
                    .as_ref(),
                expected.as_slice()
            );
        }
    }

    cleanup_on(&mut conn, storage).await.unwrap();
    let retired = if left_url == active {
        right_url
    } else {
        left_url
    };
    let retired = retired.strip_prefix("/site-icon/").unwrap();
    assert!(!storage.exists(&storage_key(retired)).await.unwrap());
    assert_eq!(
        serve(Path(retired.to_owned())).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    let reset = conn
        .transaction::<_, db::TransactionError, _>(async |conn| publish(conn, None).await)
        .await
        .unwrap();
    assert_eq!(reset.icon_url, None);
    cleanup_on(&mut conn, storage).await.unwrap();
    assert!(!storage
        .exists(&storage_key(active.strip_prefix("/site-icon/").unwrap()))
        .await
        .unwrap());

    drop((conn, concurrent));
    #[expect(
        clippy::disallowed_methods,
        reason = "DROP SCHEMA takes an identifier, not a bindable value"
    )]
    diesel::sql_query(format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&mut fixture)
        .await
        .unwrap();
}
