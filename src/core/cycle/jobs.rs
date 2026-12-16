//! One bounded attempt per tick. Record the authorized candidate before the
//! Git CAS; recovery reconciles that receipt instead of blindly rerunning it.
use super::*;
use crate::core::delivery;

struct Job<'a> {
    id: String,
    route: &'a Route,
    kind: String,
    state: String,
    attempts: usize,
    limit: usize,
    input: (String, i64),
    previous: Value,
    receipt: Value,
}

fn synchronized(c: &Connection, classifier: &str) -> Result<bool> {
    Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM inbox_cursor WHERE id=1 AND classifier=?
        AND event_count=(SELECT COUNT(*) FROM events) AND policy=(SELECT policy FROM config WHERE slot=1))",
        [classifier],|row|row.get(0))?)
}

// The producer is append-only. Unrelated signals may arrive while tests
// run. Count only evidence that the active triage policy binds to this job.
fn inputs(c: &Connection, r: &Route) -> Result<(String, i64)> {
    let policy = crate::core::Policy::load(c)?;
    let mut stmt = c.prepare(
        "SELECT code,COUNT(*) FROM events WHERE area=? AND source!='interaction' GROUP BY code",
    )?;
    let mut rows = stmt.query([&r.area])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        if policy.normalize(&row.get::<_, String>(0)?) == r.code {
            count += row.get::<_, i64>(1)?;
        }
    }
    Ok((policy.id().into(), count))
}

fn select<'a>(
    c: &Connection,
    cfg: &'a Config,
    classifier: &str,
    budget: usize,
) -> Result<Option<Job<'a>>> {
    let fresh = synchronized(c, classifier)?;
    let mut selected = None;
    let mut priority = None;
    for r in &cfg.routes {
        let mut stmt=c.prepare("SELECT kind,state,evidence_ids FROM factory_issues WHERE area=? AND code=? AND state!='inactive' ORDER BY kind")?;
        let mut rows = stmt.query([&r.area, &r.code])?;
        let mut ids = BTreeSet::<String>::new();
        let mut kinds = BTreeSet::new();
        let mut urgent = false;
        let mut held = false;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let state: String = row.get(1)?;
            if kind == "friction" {
                continue;
            }
            if cfg.triage.is_some()
                && kind == "product"
                && !matches!(state.as_str(), "backlog" | "prioritized-backlog")
            {
                held = true;
            }
            urgent |= state == "prioritized-backlog";
            kinds.insert(kind);
            ids.extend(serde_json::from_str::<Vec<String>>(
                &row.get::<_, String>(2)?,
            )?);
        }

        let kind = if kinds.contains("product") {
            "product"
        } else {
            "agent-tester"
        }
        .to_owned();
        let key = sha(&serde_json::to_vec(&(&cfg.product, r.key(), ids))?);
        // Preserve the existing budget even when observations arrive during a retry.
        let active:Option<String>=c.query_row("SELECT job FROM cycle_jobs WHERE area=? AND code=? AND state IN ('running','committing','queued','waiting') ORDER BY rowid LIMIT 1",
            [&r.area,&r.code],|row|row.get(0)).optional()?;
        let id = active.unwrap_or(key);
        let (state, attempts, previous, receipt): (String, usize, String, Option<String>) = c
            .query_row(
                "SELECT state,attempts,previous,receipt FROM cycle_jobs WHERE job=?",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .unwrap_or_else(|| ("new".into(), 0, "null".into(), None));
        let receipt: Value = serde_json::from_str(receipt.as_deref().unwrap_or("null"))?;
        let rank = match state.as_str() {
            "committing" | "running" => 0,
            _ if !fresh || held || kinds.is_empty() => continue,
            "waiting"
                if learn::approval(
                    cfg,
                    receipt["digest"]
                        .as_str()
                        .context("missing approval digest")?,
                )? =>
            {
                1
            }
            "queued" => 2,
            "new" if urgent => 3,
            "new" => 4,
            _ => continue,
        };
        if priority.is_none_or(|p| rank < p) {
            priority = Some(rank);
            selected = Some(Job {
                id,
                route: r,
                kind,
                state,
                attempts,
                limit: budget.min(r.personas.len()),
                input: inputs(c, r)?,
                previous: serde_json::from_str(&previous)?,
                receipt,
            });
        }
    }
    Ok(selected)
}

fn finish(c: &mut Connection, j: &Job<'_>, n: usize, persona: &str, result: &Value) -> Result<()> {
    let outcome = result["state"].as_str().context("missing outcome")?;
    let source = match outcome {
        "review-rejected" => "review",
        "test-failed" => "test",
        "merged" => "delivery",
        _ => "controller",
    };
    let state = match outcome {
        "blocked" if result["receipt"]["status"] == "needs-approval" => "waiting",
        "review-rejected" | "test-failed" | "interrupted" | "adapter-error" if n < j.limit => {
            "queued"
        }
        "review-rejected" | "test-failed" | "interrupted" | "adapter-error" => "exhausted",
        _ => outcome,
    };
    let t = c.transaction()?;
    let previous = if state == "waiting" {
        &j.previous
    } else {
        &result["feedback"]
    };
    t.execute(
        "UPDATE cycle_jobs SET state=?,previous=?,receipt=?,at=? WHERE job=?",
        params![
            state,
            previous.to_string(),
            result.get("receipt").map(Value::to_string),
            now(),
            j.id
        ],
    )?;
    t.execute(
        "UPDATE cycle_attempts SET outcome=?,detail=?,at=? WHERE job=? AND n=?",
        params![outcome, result.to_string(), now(), j.id, n],
    )?;
    record(
        &t,
        source,
        &j.route.area,
        &j.route.code,
        &format!("{}-{n}-{outcome}", j.id),
        &json!({"persona":persona,"outcome":outcome,"feedback":result["feedback"]}),
    )?;
    t.commit()?;
    Ok(())
}

pub(super) fn dispatch(c: &mut Connection, cfg: &Config, classifier: &str) -> Result<Value> {
    let budget = cfg.budget()?;
    let snapshot = c.transaction()?;
    let selected = select(&snapshot, cfg, classifier, budget)?;
    snapshot.commit()?;
    let Some(j) = selected else {
        return Ok(Value::Null);
    };
    let r = j.route;
    ensure!(
        delivery::product(&r.delivery)? == cfg.product,
        "wrong product for delivery route"
    );
    let mut personas = r.personas.clone();
    let preferred = learn::active(c, "swarm", &r.key(), &personas[0])?;
    if let Some(i) = personas.iter().position(|p| *p == preferred) {
        personas.swap(0, i)
    }
    if matches!(j.state.as_str(), "committing" | "running") {
        let persona: String = c.query_row(
            "SELECT persona FROM cycle_attempts WHERE job=? AND n=?",
            params![j.id, j.attempts],
            |row| row.get(0),
        )?;
        let result = if j.state == "committing" && j.receipt["head"] == delivery::head(&r.delivery)?
        {
            json!({"state":"merged","feedback":{"code":"accepted"},"receipt":j.receipt,"recovered":true})
        } else {
            json!({"state":"interrupted","feedback":{"code":"interrupted"}})
        };
        finish(c, &j, j.attempts, &persona, &result)?;
        return Ok(result);
    }
    let n = if j.state == "waiting" {
        j.attempts
    } else {
        j.attempts + 1
    };
    if n > j.limit {
        c.execute(
            "UPDATE cycle_jobs SET state='exhausted',at=? WHERE job=?",
            params![now(), j.id],
        )?;
        return Ok(json!({"state":"blocked","reason":"attempt-budget","job":j.id}));
    }
    let persona = personas.get(n - 1).context("changed route budget")?;
    let issue = json!({"id":j.id,"area":r.area,"code":r.code,"kind":j.kind,"attempt":n,"persona":persona,"previous":j.previous});
    ensure!(cfg.permitted()?, "delivery paused");
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !synchronized(&tx, classifier)? || inputs(&tx, r)? != j.input {
        return Ok(Value::Null);
    }
    tx.execute("INSERT INTO cycle_jobs VALUES(?,?,?,'running',?,'null',NULL,?)
        ON CONFLICT(job) DO UPDATE SET state='running',attempts=excluded.attempts,receipt=NULL,at=excluded.at",
        params![j.id,r.area,r.code,n,now()])?;
    tx.execute(
        "INSERT OR REPLACE INTO cycle_attempts VALUES(?,?,?,'running','{}',?)",
        params![j.id, n, persona, now()],
    )?;
    tx.commit()?;
    let mut receipt = Value::Null;
    let outcome = delivery::run_cached(&r.delivery, &issue, &cfg.cache, |change| {
        ensure!(change.product == cfg.product, "wrong product in receipt");
        let digest = sha(&serde_json::to_vec(&(&issue, change))?);
        let decision=cfg.gate(&json!({"target":"product","digest":digest,"paths":change.paths,"attempts":n,"fixed":1,"regressions":0}))?;
        receipt = json!({"digest":digest,"status":decision.status,"reason":decision.reason,"base":change.base,"head":change.head,"paths":change.paths});
        if decision.status != "allow" {
            return Ok(false);
        }
        let commit = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if inputs(&commit, r)? != j.input {
            receipt["status"] = json!("blocked");
            receipt["reason"] = json!("inbox-changed");
            return Ok(false);
        }
        commit.execute(
            "UPDATE cycle_jobs SET state='committing',receipt=? WHERE job=?",
            params![receipt.to_string(), j.id],
        )?;
        commit.commit()?;
        Ok(true)
    });
    let mut result = match outcome {
        Ok(result) => result,
        Err(e) => {
            // After an authorized Git write, leave the receipt for reconciliation.
            if receipt["status"] != "allow" {
                finish(
                    c,
                    &j,
                    n,
                    persona,
                    &json!({"state":"adapter-error","feedback":{"code":"adapter-error"}}),
                )?;
            }
            return Err(e.context("product delivery failed"));
        }
    };
    result["job"] = json!(j.id);
    result["persona"] = json!(persona);
    if let Some(key) = result.get("candidate") {
        receipt["candidate"] = key.clone();
    }
    if !receipt.is_null() {
        result["receipt"] = receipt;
    }
    finish(c, &j, n, persona, &result)?;
    Ok(result)
}
