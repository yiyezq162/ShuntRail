ALTER TABLE tasks ADD COLUMN last_order_no TEXT;
ALTER TABLE tasks ADD COLUMN last_message TEXT;
ALTER TABLE tasks ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
CREATE INDEX IF NOT EXISTS order_intents_account_status ON order_intents(account_id, status);
CREATE INDEX IF NOT EXISTS order_intents_task_status ON order_intents(task_id, status);
