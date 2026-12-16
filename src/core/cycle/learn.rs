//! A feedback probe is promoted from rotation to every sweep only after a
//! live finding and independent positive AND negative controls. A successful
//! retry can change the first persona on subsequent jobs, never its scope.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    finding: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    #[serde(default)]
    feedback: Vec<FeedbackCase>,
    #[serde(default)]
    swarm: Vec<SwarmCase>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedbackCase {
    probe: String,
    case: String,
    finding: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SwarmCase {
    area: String,
    code: String,
    passing: Vec<String>,
}

pub(super) fn active(c: &Connection, target: &str, slot: &str, default: &str) -> Result<String> {
    Ok(c.query_row(
        "SELECT value FROM cycle_revisions WHERE target=? AND slot=? ORDER BY version DESC LIMIT 1",
        [target, slot],
        |r| r.get(0),
    )
    .optional()?
    .unwrap_or_else(|| default.to_owned()))
}

impl Probe {
    pub(super) fn valid(&self, steps: &[String]) -> bool {
        (1..=12).contains(&steps.len()) && steps.iter().all(|x| self.allowed.contains(x))
    }
    fn current(&self, c: &Connection) -> Result<Vec<String>> {
        if self.allowed.is_empty() {
            return Ok(vec![]);
        }
        let raw = active(
            c,
            "feedback",
            &format!("steps/{}", self.id),
            &serde_json::to_string(&self.steps)?,
        )?;
        let steps: Vec<String> = serde_json::from_str(&raw)?;
        ensure!(
            self.valid(&steps),
            "active probe steps no longer match the operator action set"
        );
        Ok(steps)
    }
}

fn probe(p: &Probe, case: Option<&str>, steps: &[String]) -> Result<bool> {
    let mut request = json!({"probe":p.id,"area":p.area,"code":p.code,"case":case});
    if !steps.is_empty() {
        request["steps"] = json!(steps);
    }
    let result: Reply = Worker::new(&p.worker)?.call_bounded(&request, Duration::from_secs(12))?;
    Ok(result.finding)
}

pub(super) fn explore(c: &mut Connection, cfg: &Config) -> Result<Vec<Value>> {
    let mut selected = Vec::new();
    let mut shadow = Vec::new();
    for p in &cfg.probes {
        if active(c, "feedback", &p.id, "shadow")? == "continuous" {
            selected.push(p);
        } else {
            // Give the least recently explored hypothesis the next free slot.
            // For equal ages, investigate observed areas before cold ones.
            let (seq,seen):(i64,bool)=c.query_row("SELECT COALESCE((SELECT seq FROM cycle_sensors WHERE probe=?),0),
                EXISTS(SELECT 1 FROM events WHERE area=?) OR EXISTS(SELECT 1 FROM cycle_evidence WHERE area=?)
                OR EXISTS(SELECT 1 FROM dream_findings WHERE probe=?)",
                params![p.id,p.area,p.area,p.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
            shadow.push(((seq, !seen), p));
        }
    }
    if let Some((_, p)) = shadow.into_iter().min_by_key(|x| x.0) {
        selected.push(p);
    }
    let mut findings = Vec::new();
    for p in selected {
        ensure!(cfg.permitted()?, "probe permission expired");
        let result = probe(p, None, &p.current(c)?);
        let t = c.transaction()?;
        let before: bool = t
            .query_row(
                "SELECT failed FROM cycle_sensors WHERE probe=?",
                [&p.id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false);
        let seq: i64 = t.query_row(
            "SELECT COALESCE(MAX(seq),0)+1 FROM cycle_sensors",
            [],
            |r| r.get(0),
        )?;
        let mut id = None;
        let failed = match result {
            Err(e) => {
                eprintln!("probe {} unavailable: {e:#}", p.id);
                findings.push(json!({"probe":p.id,"state":"unavailable"}));
                before
            }
            Ok(finding) => {
                if finding && !before {
                    let event = Event {
                        event_id: format!("probe-{}", uuid::Uuid::new_v4()),
                        source: "agent-tester".into(),
                        area: p.area.clone(),
                        code: p.code.clone(),
                    };
                    put(&t, &event)?;
                    record(
                        &t,
                        "probe",
                        &p.area,
                        &p.code,
                        &event.event_id,
                        &json!({"probe":p.id}),
                    )?;
                    findings.push(json!({"probe":p.id,"event":event.event_id,"state":"finding"}));
                    id = Some(event.event_id);
                }
                finding
            }
        };
        t.execute("INSERT INTO cycle_sensors VALUES (?,?,?,?) ON CONFLICT(probe) DO UPDATE SET
            failed=excluded.failed,seq=excluded.seq,event=COALESCE(excluded.event,cycle_sensors.event)",
            params![p.id,failed,seq,id])?;
        t.commit()?;
    }
    Ok(findings)
}

#[derive(Serialize)]
struct Candidate<'a> {
    target: &'a str,
    slot: &'a str,
    previous: &'a str,
    proposed: &'a str,
    evidence: &'a str,
    suite: &'a str,
    contract: String,
}

fn consider(
    c: &mut Connection,
    cfg: &Config,
    candidate: Candidate<'_>,
    scores: impl FnOnce() -> Result<(u32, u32)>,
) -> Result<Option<Value>> {
    let digest = sha(&serde_json::to_vec(&candidate)?);
    let prior: Option<String> = c
        .query_row(
            "SELECT status FROM cycle_changes WHERE digest=?",
            [&digest],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(state) = prior
        && (state != "needs-approval" || !approval(cfg, &digest)?)
    {
        return Ok(None);
    }
    let (fixed, regressions) = scores()?;
    let receipt = json!({"target":candidate.target,"digest":digest,"fixed":fixed,"regressions":regressions,"attempts":1,"paths":[format!("{}.json",candidate.target)]});
    let decision = cfg.gate(&receipt)?;
    if decision.status == "allow" {
        ensure!(fixed > 0 && regressions == 0, "unsafe improvement verdict");
    }
    ensure!(
        sha(&fs::read(cfg.control.join("eval.json"))?) == candidate.suite,
        "evaluation suite changed during comparison"
    );
    let t = c.transaction()?;
    t.execute(
        "INSERT OR REPLACE INTO cycle_changes VALUES (?,?,?,?,?,?,?,?,?,?)",
        params![
            digest,
            now(),
            candidate.target,
            candidate.slot,
            candidate.previous,
            candidate.proposed,
            candidate.evidence,
            receipt.to_string(),
            decision.status,
            decision.reason
        ],
    )?;
    if decision.status == "allow" {
        t.execute("INSERT INTO cycle_revisions(target,slot,value,digest,action,at) VALUES(?,?,?,?,'promote',?)",
            params![candidate.target,candidate.slot,candidate.proposed,digest,now()])?;
        t.execute("UPDATE cycle_changes SET status='superseded' WHERE target=? AND slot=? AND status='needs-approval'",
            [candidate.target,candidate.slot])?;
    }
    t.commit()?;
    Ok(Some(
        json!({"target":candidate.target,"slot":candidate.slot,"status":decision.status,"reason":decision.reason,"digest":digest,"fixed":fixed,"regressions":regressions}),
    ))
}

pub(super) fn approval(cfg: &Config, digest: &str) -> Result<bool> {
    let file = cfg.control.join("approval");
    Ok(file.try_exists()? && fs::read_to_string(file)?.trim() == digest)
}

pub(super) fn improve(c: &mut Connection, cfg: &Config) -> Result<Vec<Value>> {
    let path = cfg.control.join("eval.json");
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    ensure!(
        path.symlink_metadata()?.is_file() && path.metadata()?.len() <= 65536,
        "invalid control suite"
    );
    let data = fs::read(path)?;
    let suite: Suite = serde_json::from_slice(&data)?;
    ensure!(
        suite.feedback.len() <= 128 && suite.swarm.len() <= 256,
        "oversized assessment"
    );
    let hash = sha(&data);
    let mut updates = vec![];
    for p in &cfg.probes {
        if active(c, "feedback", &p.id, "shadow")? != "shadow" {
            continue;
        }
        let event: Option<String> = c
            .query_row(
                "SELECT event FROM cycle_sensors WHERE probe=? AND event IS NOT NULL",
                [&p.id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(evidence) = event else { continue };
        let tests: Vec<_> = suite.feedback.iter().filter(|x| x.probe == p.id).collect();
        if !tests.iter().any(|x| x.finding) || !tests.iter().any(|x| !x.finding) {
            continue;
        }
        ensure!(
            tests.iter().all(|x| token(&x.case))
                && tests.iter().map(|x| &x.case).collect::<BTreeSet<_>>().len() == tests.len(),
            "invalid feedback controls"
        );
        let current = p.current(c)?;
        let candidate = Candidate {
            target: "feedback",
            slot: &p.id,
            previous: "shadow",
            proposed: "continuous",
            evidence: &evidence,
            suite: &hash,
            contract: sha(&serde_json::to_vec(&(
                p,
                &current,
                sha(&fs::read(&p.worker)?),
            ))?),
        };
        if let Some(result) = consider(c, cfg, candidate, || {
            let (mut fixed, mut regressions) = (0, 0);
            for case in tests {
                ensure!(cfg.permitted()?, "evaluation paused");
                // Outside the occasional shadow slot this check was absent.
                // Only newly caught positives count; every false alarm vetoes.
                if probe(p, Some(&case.case), &current)? {
                    if case.finding {
                        fixed += 1
                    } else {
                        regressions += 1
                    }
                }
            }
            Ok((fixed, regressions))
        })? {
            updates.push(result);
        }
    }
    if let Some(model) = &cfg.strategy_model
        && let Some(result) = design(c, cfg, &suite, &hash, model)?
    {
        updates.push(result);
    }
    for route in &cfg.routes {
        let key = route.key();
        let previous = active(c, "swarm", &key, &route.personas[0])?;
        let success:Option<(String,String)>=c.query_row(
            "SELECT j.job,a.persona FROM cycle_jobs j JOIN cycle_attempts a ON a.job=j.job
             WHERE j.area=? AND j.code=? AND j.state='merged' AND a.outcome='merged' AND a.n>1
             AND EXISTS(SELECT 1 FROM cycle_attempts b WHERE b.job=j.job AND b.persona=? AND b.outcome IN ('test-failed','review-rejected'))
             ORDER BY j.rowid DESC LIMIT 1",params![route.area,route.code,previous],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((job, persona)) = success else {
            continue;
        };
        if !route.personas.contains(&persona) || persona == previous {
            continue;
        }
        let cases: Vec<_> = suite
            .swarm
            .iter()
            .filter(|x| x.area == route.area && x.code == route.code)
            .collect();
        if cases.is_empty() {
            continue;
        }
        let candidate = Candidate {
            target: "swarm",
            slot: &key,
            previous: &previous,
            proposed: &persona,
            evidence: &job,
            suite: &hash,
            contract: sha(&serde_json::to_vec(&(
                route,
                sha(&fs::read(&route.delivery)?),
            ))?),
        };
        if let Some(result) = consider(c, cfg, candidate, || {
            let (mut fixed, mut regressions) = (0, 0);
            for case in cases {
                match (
                    case.passing.contains(&previous),
                    case.passing.contains(&persona),
                ) {
                    (true, false) => regressions += 1,
                    (false, true) => fixed += 1,
                    _ => {}
                }
            }
            Ok((fixed, regressions))
        })? {
            updates.push(result);
        }
    }
    Ok(updates)
}

// The operator can revert only the current revision of its own slot. The
// evidence digest remains retired, so the next sweep cannot reapply it.
pub(super) fn revert(c: &mut Connection, cfg: &Config) -> Result<Value> {
    let path = cfg.control.join("rollback");
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    ensure!(
        path.symlink_metadata()?.is_file() && path.metadata()?.len() <= 128,
        "invalid rollback ticket"
    );
    let data = fs::read_to_string(path)?;
    let digest = data.trim();
    let t = c.transaction()?;
    let (target, key, value, state): (String, String, String, String) = t
        .query_row(
            "SELECT target,slot,previous,status FROM cycle_changes WHERE digest=?",
            [digest],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .context("unknown rollback digest")?;
    if state == "reverted" {
        return Ok(Value::Null);
    }
    let latest:String=t.query_row("SELECT digest FROM cycle_revisions WHERE target=? AND slot=? ORDER BY version DESC LIMIT 1",[&target,&key],|r|r.get(0))?;
    ensure!(
        latest == digest && state == "allow",
        "only the current revision can be reverted"
    );
    t.execute(
        "UPDATE cycle_changes SET status='reverted' WHERE digest=?",
        [digest],
    )?;
    t.execute("INSERT INTO cycle_revisions(target,slot,value,digest,action,at) VALUES(?,?,?,?,'rollback',?)",params![target,key,value,digest,now()])?;
    t.commit()?;
    Ok(json!({"target":target,"slot":key,"digest":digest}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Design {
    steps: Vec<String>,
}

// One new model call at most per sweep. Only a typed action sequence is
// mutable. Never send test fixtures, expected labels or product text.
fn design(
    c: &mut Connection,
    cfg: &Config,
    suite: &Suite,
    hash: &str,
    model: &Model,
) -> Result<Option<Value>> {
    for p in cfg.probes.iter().filter(|p| !p.allowed.is_empty()) {
        let tests: Vec<_> = suite.feedback.iter().filter(|x| x.probe == p.id).collect();
        if !tests.iter().any(|x| x.finding) || !tests.iter().any(|x| !x.finding) {
            continue;
        }
        ensure!(
            tests.iter().all(|x| token(&x.case))
                && tests.iter().map(|x| &x.case).collect::<BTreeSet<_>>().len() == tests.len(),
            "invalid control cases"
        );
        let signal:Option<(String,String,String)>=c.query_row(
            "SELECT evidence,source,signal FROM (
               SELECT evidence,source,json_extract(detail,'$.feedback.code') AS signal, id AS seq, 0 AS priority
               FROM cycle_evidence WHERE area=?1 AND code=?2 AND source IN ('test','review')
               UNION ALL SELECT event_id,source,code,rowid,1 FROM events WHERE area=?1
                 AND source IN ('human','tester','review','runtime','agent-tester') AND code=?2
             ) AS observations WHERE NOT EXISTS(SELECT 1 FROM cycle_designs d WHERE d.probe=?3 AND d.evidence=observations.evidence AND (d.proposed IS NOT NULL OR d.tries>=2))
             ORDER BY priority,seq DESC LIMIT 1",
            params![p.area,p.code,p.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let current = p.current(c)?;
        let previous = serde_json::to_string(&current)?;
        let slot = format!("steps/{}", p.id);
        let mut fresh = false;
        let awaiting:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM cycle_changes WHERE slot=? AND target='feedback' AND status='needs-approval')",[&slot],|r|r.get(0))?;
        if !awaiting && let Some((evidence, source, signal)) = signal {
            ensure!(
                cfg.permitted()? && token(&signal),
                "probe design paused or invalid signal"
            );
            let id = sha(&serde_json::to_vec(&(&p.id, &evidence))?);
            c.execute(
                "INSERT INTO cycle_designs(id,probe,evidence,prior,at) VALUES(?,?,?,?,?)
                 ON CONFLICT(id) DO UPDATE SET prior=excluded.prior,at=excluded.at,tries=cycle_designs.tries+1",
                params![id, p.id, evidence, previous, now()],
            )?;
            let req = json!({"role":"design-probe","probe":p.id,"area":p.area,"code":p.code,"allowed":p.allowed,
                "current":current,"source":source,"signal":signal});
            let result: Result<Design> = Worker::new(&model.worker)?
                .with_model_config(Some(&model.config))?
                .call_bounded(&req, Duration::from_secs(60));
            match result {
                Ok(proposal) if p.valid(&proposal.steps) && current != proposal.steps => {
                    c.execute(
                        "UPDATE cycle_designs SET proposed=? WHERE id=?",
                        params![serde_json::to_string(&proposal.steps)?, id],
                    )?;
                    fresh = true;
                }
                _ => {
                    return Ok(Some(
                        json!({"target":"feedback","slot":slot,"status":"blocked","reason":"invalid-design"}),
                    ));
                }
            }
        }
        // Keep the exact proposed sequence on a pending human decision.
        let proposals=c.prepare("SELECT evidence,proposed FROM cycle_designs WHERE probe=? AND prior=? AND proposed IS NOT NULL ORDER BY rowid DESC LIMIT 32")?
            .query_map(params![p.id,previous],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for (evidence, proposed) in proposals {
            let next: Vec<String> = serde_json::from_str(&proposed)?;
            if !p.valid(&next) {
                continue;
            }
            let candidate = Candidate {
                target: "feedback",
                slot: &slot,
                previous: &previous,
                proposed: &proposed,
                evidence: &evidence,
                suite: hash,
                contract: sha(&serde_json::to_vec(&(p, sha(&fs::read(&p.worker)?)))?),
            };
            if let Some(decision) = consider(c, cfg, candidate, || {
                let (mut fixed, mut regressions) = (0, 0);
                for case in &tests {
                    ensure!(cfg.permitted()?, "evaluation paused");
                    let before = probe(p, Some(&case.case), &current)? == case.finding;
                    let after = probe(p, Some(&case.case), &next)? == case.finding;
                    if !before && after {
                        fixed += 1
                    }
                    if before && !after {
                        regressions += 1
                    }
                }
                Ok((fixed, regressions))
            })? {
                return Ok(Some(decision));
            }
        }
        if fresh {
            return Ok(None);
        }
    }
    Ok(None)
}
