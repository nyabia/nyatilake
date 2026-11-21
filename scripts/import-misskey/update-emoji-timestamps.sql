UPDATE misskey_emoji_assets a SET updated_at = e."updatedAt"
FROM mk.emoji e
WHERE a.old_id=e.id AND a.name=e.name AND a.host IS NOT DISTINCT FROM e.host
  AND a.original_url IS NOT DISTINCT FROM e."originalUrl"
  AND a.updated_at IS DISTINCT FROM e."updatedAt";
