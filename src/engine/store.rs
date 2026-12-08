use super::adapter::s;
use chrono::{Local, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value as V, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Instant,
};
const CLIENT_DISCONNECTED: &str = "client_disconnected";

#[derive(Clone)]
pub struct Store(Arc<Mutex<Connection>>);
impl Store {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS usage(hour TEXT NOT NULL,model TEXT NOT NULL,requests INTEGER NOT NULL,failed INTEGER NOT NULL,missing INTEGER NOT NULL,input INTEGER,output INTEGER,tokens INTEGER,PRIMARY KEY(hour,model)); CREATE TABLE IF NOT EXISTS request_log(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL,started INTEGER NOT NULL,method TEXT NOT NULL,path TEXT NOT NULL,model TEXT,status INTEGER,duration INTEGER NOT NULL,upstream TEXT,attempts INTEGER NOT NULL,reason TEXT); CREATE TRIGGER IF NOT EXISTS trim_request_log AFTER INSERT ON request_log BEGIN DELETE FROM request_log WHERE seq<=NEW.seq-10000; END;")?;
        Ok(Self(Arc::new(Mutex::new(db))))
    }
    pub fn report(&self, c: &V) -> anyhow::Result<V> {
        let db = self.0.lock().unwrap();
        if c["op"] == "logs" {
            let mut stmt=db.prepare("SELECT seq,id,started,method,path,model,status,duration,upstream,attempts,reason FROM request_log WHERE (?1=0 OR reason != ?3) AND (?2=0 OR seq<?2) ORDER BY seq DESC LIMIT 51")?;
            let mut rows=stmt.query_map(params![c["errors"].as_bool().unwrap_or(true),c["before"].as_i64().unwrap_or(0), CLIENT_DISCONNECTED],|r|Ok(json!({"seq":r.get::<_,i64>(0)?,"id":r.get::<_,String>(1)?,"started":r.get::<_,i64>(2)?,"method":r.get::<_,String>(3)?,"path":r.get::<_,String>(4)?,"model":r.get::<_,Option<String>>(5)?,"status":r.get::<_,Option<i64>>(6)?,"duration":r.get::<_,i64>(7)?,"upstream":r.get::<_,Option<String>>(8)?,"attempts":r.get::<_,i64>(9)?,"reason":r.get::<_,Option<String>>(10)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let more = rows.len() > 50;
            rows.truncate(50);
            return Ok(json!({"event":"logs","rows":rows,"more":more}));
        }
        let len = match s(&c["period"]) {
            "hour" => 13,
            "day" => 10,
            "month" => 7,
            "total" => 0,
            _ => anyhow::bail!("无效的统计周期"),
        };
        let mut stmt=db.prepare("SELECT substr(hour,1,?1),sum(requests),sum(failed),sum(missing),sum(input),sum(output),sum(tokens) FROM usage WHERE (?2='' OR model=?2) GROUP BY 1 ORDER BY 1 DESC LIMIT 25 OFFSET ?3")?;
        let mut rows=stmt.query_map(params![len,s(&c["model"]),c["page"].as_i64().unwrap_or(0).saturating_mul(24)],|r|Ok(json!({"period":r.get::<_,String>(0)?,"requests":r.get::<_,i64>(1)?,"failed":r.get::<_,i64>(2)?,"missing":r.get::<_,i64>(3)?,"input":r.get::<_,Option<i64>>(4)?,"output":r.get::<_,Option<i64>>(5)?,"tokens":r.get::<_,Option<i64>>(6)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let more = rows.len() > 24;
        rows.truncate(24);
        let models = db
            .prepare("SELECT DISTINCT model FROM usage ORDER BY model")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"event":"usage","rows":rows,"more":more,"models":models}))
    }
}
pub struct Trace {
    store: Store,
    pub id: String,
    started: i64,
    clock: Instant,
    method: String,
    path: String,
    pub model: Option<String>,
    pub status: u16,
    pub upstream: Option<String>,
    pub attempts: u32,
    pub reason: Option<String>,
    pub counts: [Option<i64>; 3],
}
impl Trace {
    pub fn new(store: Store, method: &str, path: &str) -> Self {
        Self {
            store,
            id: uuid::Uuid::new_v4().to_string(),
            started: Utc::now().timestamp_millis(),
            clock: Instant::now(),
            method: method.into(),
            path: path.into(),
            model: None,
            status: 499,
            upstream: None,
            attempts: 0,
            reason: Some(CLIENT_DISCONNECTED.into()),
            counts: [None; 3],
        }
    }
    pub fn usage(&mut self, v: &V) {
        let u = &v["usage"];
        let get = |k: &str| u[k].as_i64().filter(|n| (0..=9007199254740991).contains(n));
        let i = get("input_tokens").or(get("prompt_tokens"));
        let o = get("output_tokens").or(get("completion_tokens"));
        let t = get("total_tokens").or_else(|| i?.checked_add(o?));
        if i.or(o).or(t).is_some() {
            self.counts = [i, o, t]
        }
    }
}
impl Drop for Trace {
    fn drop(&mut self) {
        let db = self.store.0.lock().unwrap();
        let [i, o, t] = self.counts;
        let dur = self.clock.elapsed().as_millis() as i64;
        let _=db.execute("INSERT INTO request_log(id,started,method,path,model,status,duration,upstream,attempts,reason) VALUES(?,?,?,?,?,?,?,?,?,?)",params![self.id,self.started,self.method,self.path,self.model,self.status,dur,self.upstream,self.attempts,self.reason]);
        if let Some(model) = &self.model {
            let _=db.execute("INSERT INTO usage VALUES(?,?,1,?,?,?,?,?) ON CONFLICT(hour,model) DO UPDATE SET requests=requests+1,failed=failed+excluded.failed,missing=missing+excluded.missing,input=coalesce(input+excluded.input,input,excluded.input),output=coalesce(output+excluded.output,output,excluded.output),tokens=coalesce(tokens+excluded.tokens,tokens,excluded.tokens)",params![Local::now().format("%Y-%m-%d %H").to_string(),model,self.reason.as_deref().is_some_and(|reason| reason != CLIENT_DISCONNECTED),t.is_none(),i,o,t]);
        }
    }
}
