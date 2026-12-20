-- Add an auditable terminal state for a payment attempt whose railway order
-- was explicitly confirmed cancelled before payment success was observed.
CREATE TABLE payment_attempts_v8 (
    account_id TEXT NOT NULL,
    order_no TEXT NOT NULL,
    task_id TEXT,
    amount_minor INTEGER NOT NULL CHECK (amount_minor > 0),
    status TEXT NOT NULL CHECK (status IN ('Observed', 'Submitted', 'Verified', 'Cancelled')),
    PRIMARY KEY (account_id, order_no)
);
INSERT INTO payment_attempts_v8 (account_id, order_no, task_id, amount_minor, status)
SELECT account_id, order_no, task_id, amount_minor, status FROM payment_attempts;
DROP TABLE payment_attempts;
ALTER TABLE payment_attempts_v8 RENAME TO payment_attempts;
CREATE INDEX payment_attempts_task ON payment_attempts (account_id, task_id, status);
