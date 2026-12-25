-- Someone's lessons, latest first: until now each question about them read everyone's.
CREATE INDEX ix_learning_sessions_user_completed ON learning_sessions (user_id, completed_at);
