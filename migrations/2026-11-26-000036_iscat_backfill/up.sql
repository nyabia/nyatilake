UPDATE accounts AS a SET is_cat = true FROM federation_actors AS f
WHERE a.id = f.account_id AND a.host IS NOT NULL AND NOT a.is_cat AND f.raw_json -> 'isCat' = 'true'::jsonb;
