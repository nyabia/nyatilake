CREATE TABLE custom_emojis (
    name TEXT PRIMARY KEY CHECK (name ~ '^[A-Za-z0-9_]{1,100}$')
);

UPDATE reactions AS r
SET emoji = ':' || trim(both ':' from r.emoji) || '@' || a.host || ':'
FROM accounts AS a
WHERE a.id = r.account_id AND a.host IS NOT NULL AND r.emoji ~ '^:[A-Za-z0-9_]{1,100}:$';
