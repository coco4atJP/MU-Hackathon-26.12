CREATE TABLE IF NOT EXISTS events (event_id TEXT PRIMARY KEY,source TEXT NOT NULL,area TEXT NOT NULL,code TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS config (slot INTEGER PRIMARY KEY CHECK(slot=1),policy TEXT NOT NULL);
INSERT OR IGNORE INTO config VALUES (1,'exact-v1');
CREATE TABLE IF NOT EXISTS decisions (id INTEGER PRIMARY KEY, at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,action TEXT NOT NULL,previous TEXT NOT NULL,next TEXT NOT NULL,evidence TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS feedback_product (id INTEGER PRIMARY KEY CHECK(id=1),name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS feedback_receipts (event_id TEXT PRIMARY KEY,port TEXT NOT NULL,at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
CREATE TABLE IF NOT EXISTS dream_findings (suite TEXT NOT NULL,policy TEXT NOT NULL,probe TEXT NOT NULL,first_observed_at TEXT NOT NULL,finding TEXT NOT NULL,PRIMARY KEY(suite,policy,probe));
CREATE TABLE IF NOT EXISTS factory_issues (id TEXT PRIMARY KEY,kind TEXT NOT NULL,area TEXT NOT NULL,code TEXT NOT NULL,state TEXT NOT NULL,evidence_ids TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(kind,area,code));
CREATE TABLE IF NOT EXISTS inbox_cursor (id INTEGER PRIMARY KEY CHECK(id=1),event_count INTEGER NOT NULL,policy TEXT NOT NULL,classifier TEXT NOT NULL DEFAULT 'abstaining-baseline-v1');
CREATE TABLE IF NOT EXISTS swarm_board (seq INTEGER PRIMARY KEY AUTOINCREMENT,run TEXT NOT NULL,origin TEXT NOT NULL,position INTEGER NOT NULL,at TEXT NOT NULL,event TEXT NOT NULL,details TEXT NOT NULL,UNIQUE(run,origin,position));
CREATE TABLE IF NOT EXISTS runtime_state (id INTEGER PRIMARY KEY CHECK(id=1),heartbeat REAL NOT NULL,last_dream REAL,import_errors INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS dialogue_profile (
    id INTEGER PRIMARY KEY CHECK(id=1),
    long_term_goal TEXT NOT NULL,
    why TEXT NOT NULL,
    guardrails TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dialogue_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    role TEXT NOT NULL CHECK(role IN ('human','factory')),
    body TEXT NOT NULL,
    at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS dialogue_messages_order ON dialogue_messages(id);
CREATE TABLE IF NOT EXISTS dialogue_alignments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    subject TEXT NOT NULL,
    choice TEXT NOT NULL CHECK(choice IN ('agree','hold','review')),
    at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS dialogue_alignments_subject ON dialogue_alignments(subject,id);
