//! Local operator intake. A request contributes ordinary evidence, never a grant.
use super::*;
use rusqlite::TransactionBehavior;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS cycle_operator_requests(
    event_id TEXT PRIMARY KEY REFERENCES events(event_id),
    note TEXT NOT NULL,
    submitted_at INTEGER NOT NULL,
    job TEXT REFERENCES cycle_jobs(job)
)";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    id: String,
    area: String,
    code: String,
    #[serde(default)]
    note: String,
}

impl Request {
    fn valid(&self) -> bool {
        self.id.len() == 32
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && token(&self.area)
            && token(&self.code)
            && self.note.chars().count() <= 500
            && self
                .note
                .chars()
                .all(|ch| !ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
    }
}

pub struct Intake {
    product: String,
    routes: BTreeSet<(String, String)>,
}

fn product_matches(c: &Connection, product: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM feedback_product WHERE id=1 AND name=?1)",
        [product],
        |row| row.get(0),
    )?)
}

impl Intake {
    pub fn open(path: &Path, config: &Path) -> Result<Self> {
        let cfg = Config::load(config)?;
        let c = db(path)?;
        c.execute_batch(include_str!("schema.sql"))?;
        c.execute_batch(SCHEMA)?;
        Ok(Self {
            product: cfg.product,
            routes: cfg.routes.into_iter().map(|r| (r.area, r.code)).collect(),
        })
    }

    /// None means the input is invalid or reused with different content.
    pub fn submit(&self, path: &Path, input: Request) -> Result<Option<String>> {
        if !input.valid()
            || !self
                .routes
                .contains(&(input.area.clone(), input.code.clone()))
        {
            return Ok(None);
        }
        let mut c = db(path)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            product_matches(&tx, &self.product)?,
            "cycle product not bound"
        );
        let event_id = format!("op-{}", input.id);
        let note = input.note.trim();
        let stored = tx
            .query_row(
                "SELECT r.note,e.area,e.code FROM cycle_operator_requests r
             JOIN events e ON e.event_id=r.event_id WHERE r.event_id=?1",
                [&event_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((saved, area, code)) = stored {
            return Ok(
                (saved == note && area == input.area && code == input.code).then_some(event_id)
            );
        }
        // Use the exact configured route, not a different route redirected by a policy alias.
        if crate::core::Policy::load(&tx)?.normalize(&input.code) != input.code {
            return Ok(None);
        }
        let inserted = put(
            &tx,
            &Event {
                event_id: event_id.clone(),
                source: "human".into(),
                area: input.area,
                code: input.code,
            },
        )?;
        if !inserted {
            // An independently collected event is not an operator receipt.
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO cycle_operator_requests(event_id,note,submitted_at) VALUES (?1,?2,?3)",
            params![event_id, note, now()],
        )?;
        tx.commit()?;
        Ok(Some(event_id))
    }

    pub fn status(&self, path: &Path) -> Result<Value> {
        let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        c.busy_timeout(Duration::from_secs(2))?;
        let bound = product_matches(&c, &self.product)?;
        let mut items = Vec::new();
        if bound {
            let mut stmt = c.prepare(
                "SELECT r.event_id,e.area,e.code,r.note,r.submitted_at,j.state,j.attempts,
                  j.job,
                  (SELECT i.state FROM factory_issues i
                   WHERE i.area=e.area AND i.code=e.code AND i.kind='product'
                    AND i.state!='inactive'
                    AND EXISTS(SELECT 1 FROM json_each(i.evidence_ids) WHERE value=e.event_id))
                 FROM cycle_operator_requests r JOIN events e ON e.event_id=r.event_id
                   LEFT JOIN cycle_jobs j ON j.job=r.job
                 ORDER BY r.rowid DESC LIMIT 20",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let state = row.get::<_, Option<String>>(5)?;
                let triage = row.get::<_, Option<String>>(8)?;
                items.push(json!({
                    "id":row.get::<_,String>(0)?, "area":row.get::<_,String>(1)?,
                    "code":row.get::<_,String>(2)?, "note":row.get::<_,String>(3)?,
                    "submitted_at":row.get::<_,i64>(4)?,
                    "state":state.unwrap_or_else(|| if triage.as_deref().is_some_and(|x| x!="backlog" && x!="prioritized-backlog") {
                        "triage".into()
                    } else { "received".into() }),
                    "attempts":row.get::<_,Option<i64>>(6)?.unwrap_or(0),
                    "job":row.get::<_,Option<String>>(7)?,
                }));
            }
        }
        Ok(json!({"ready":bound,"routes":self.routes,"items":items}))
    }
}

// Bind evidence from the snapshot that passed the dispatch recheck.
// Do not attribute new reports to a terminal job by route alone.
pub(super) fn attach_job(c: &Connection, job: &str, evidence: &BTreeSet<String>) -> Result<()> {
    c.execute_batch(SCHEMA)?;
    c.execute(
        "UPDATE cycle_operator_requests SET job=?1
         WHERE (job IS NULL OR job IN (SELECT job FROM cycle_jobs WHERE state='superseded'))
         AND event_id IN (SELECT value FROM json_each(?2))",
        params![job, serde_json::to_string(evidence)?],
    )?;
    Ok(())
}
