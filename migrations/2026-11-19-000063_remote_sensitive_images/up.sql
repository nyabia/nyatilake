CREATE FUNCTION remote_image_sensitive(object jsonb, attachment_pos integer) RETURNS boolean
LANGUAGE sql IMMUTABLE AS $$
  SELECT coalesce(object->'sensitive'<>'false'::jsonb, false) OR coalesce(
      (CASE jsonb_typeof(object->'attachment')
        WHEN 'array' THEN object->'attachment'->(attachment_pos-1)
        ELSE object->'attachment' END)->'sensitive'<>'false'::jsonb, false)
$$;
