-- Running summary of a chat's older history, used once it no longer fits
-- the model's context window verbatim.

ALTER TABLE chats ADD COLUMN summary TEXT;
ALTER TABLE chats ADD COLUMN summary_until TEXT;
