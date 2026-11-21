WITH paths(url) AS (
    SELECT original_url FROM misskey_media_files
    UNION SELECT thumbnail_url FROM misskey_media_files
    UNION SELECT webpublic_url FROM misskey_media_files
    UNION SELECT source_url FROM misskey_profile_assets
    UNION SELECT original_url FROM misskey_emoji_assets
    UNION SELECT public_url FROM misskey_emoji_assets
)
SELECT json_build_object('url', url)
FROM paths
WHERE starts_with(url, rtrim(:'origin', '/') || '/')
ORDER BY url;
