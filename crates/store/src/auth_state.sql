-- auth_state.sqlite: ended sessions and the sign-in budgets.
CREATE TABLE otp_requests (
    email VARCHAR NOT NULL,
    ts    DOUBLE NOT NULL
);
CREATE TABLE rate_limit_events (
    endpoint  VARCHAR NOT NULL,
    ip        VARCHAR NOT NULL,
    ts        DOUBLE NOT NULL
);
CREATE TABLE revoked_jtis (
    jti        VARCHAR PRIMARY KEY,
    exp        DOUBLE NOT NULL,
    revoked_at DOUBLE NOT NULL
);
CREATE INDEX idx_otp_email ON otp_requests (email, ts);
CREATE INDEX idx_rl_key ON rate_limit_events (endpoint, ip, ts);
