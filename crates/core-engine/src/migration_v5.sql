CREATE TABLE payment_attempts (
    account_id TEXT NOT NULL,
    order_no TEXT NOT NULL,
    task_id TEXT,
    amount_minor INTEGER NOT NULL CHECK (amount_minor > 0),
    status TEXT NOT NULL CHECK (status IN ('Observed', 'Submitted', 'Verified', 'Cancelled')),
    PRIMARY KEY (account_id, order_no)
);
CREATE INDEX payment_attempts_task ON payment_attempts (account_id, task_id, status);
