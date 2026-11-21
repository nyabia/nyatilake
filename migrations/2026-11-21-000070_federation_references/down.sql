DROP FUNCTION attach_public_federation_replies(text,text);
DROP TABLE federation_pending_replies;
ALTER TABLE notes DROP COLUMN reference_only;
