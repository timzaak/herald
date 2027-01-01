ALTER TABLE payment_event ADD COLUMN retry_count INT NOT NULL DEFAULT 0;

COMMENT ON COLUMN payment_event.retry_count IS
    'Failed sweep attempts. At the limit the event stays unprocessed and leaves the sweep until manual review and counter reset.';
