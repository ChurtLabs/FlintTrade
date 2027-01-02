-- emergency_intents.sqlite: the kill switch latch and the emergency broker writes.
CREATE TABLE emergency_episode_targets (
    episode_id INTEGER NOT NULL,
    selector TEXT NOT NULL,
    PRIMARY KEY (episode_id, selector),
    FOREIGN KEY (episode_id) REFERENCES emergency_episodes(episode_id)
);
CREATE TABLE emergency_episodes (
    episode_id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    selector TEXT NOT NULL,
    session_key TEXT NOT NULL,
    reason_hash TEXT NOT NULL,
    state TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    settled_at TEXT
);
CREATE TABLE emergency_intents (
    intent_id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    selector TEXT NOT NULL,
    parent_verb TEXT NOT NULL,
    verb TEXT NOT NULL,
    payload_hash TEXT NOT NULL,
    scope TEXT NOT NULL,
    target_order_id TEXT NOT NULL DEFAULT '',
    exit_tag TEXT NOT NULL DEFAULT '',
    broker_order_ids_json TEXT NOT NULL DEFAULT '[]',
    state TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    episode_id INTEGER,
    created_at TEXT NOT NULL,
    acknowledged_at TEXT,
    settled_at TEXT
);
CREATE UNIQUE INDEX uq_active_emergency_episode
    ON emergency_episodes (source, selector)
    WHERE state = 'active';
CREATE UNIQUE INDEX uq_active_emergency_intent
    ON emergency_intents (selector, parent_verb, scope)
    WHERE state IN ('reserved', 'acknowledged', 'outcome_unknown');
