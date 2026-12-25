-- support-phone:
-- 1) Monotonic phone_version on account to atomically invalidate outstanding SMS OTPs
--    on bind, rebind (including A -> B -> A cycles), unbind, and self-deletion.
-- 2) Per-Client-App phone policy, independent OIDC phone-read authorization, and default locale.
ALTER TABLE account
    ADD COLUMN phone_version BIGINT NOT NULL DEFAULT 0;

ALTER TABLE client_app
    ADD COLUMN phone_policy TEXT NOT NULL DEFAULT 'inherit'
        CHECK (phone_policy IN ('inherit', 'disabled', 'bind_only', 'sms_otp_only', 'password_only')),
    ADD COLUMN allow_phone_read BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN default_locale TEXT;
