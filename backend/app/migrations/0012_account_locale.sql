-- email-enhance: persist user's preferred locale (BCP 47 tag, e.g. en, zh-CN, zh-TW).
-- Nullable: NULL means fall back to Accept-Language and then default "en".
ALTER TABLE account ADD COLUMN locale TEXT;
