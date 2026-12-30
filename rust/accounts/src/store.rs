//! What is kept, and the rules for changing it. Every rule that counts or compares runs inside one transaction that
//! holds the person's lock, so two devices at once cannot get past it.

use crate::token::Person;
use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod};
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};
use tokio_postgres::{Client, GenericClient, NoTls, Transaction};

pub const MAX_BOX: usize = 64 * 1024;
pub const MAX_DEVICES: usize = 20;
pub const MAX_NOTE: usize = 4_096;
const WRITES_PER_HOUR: i64 = 60;
const APPROVALS_PER_HOUR: i64 = 5;
/// The current box and the four before it are always kept.
const VERSIONS_KEPT: i64 = 5;
/// All of a person's boxes together, the current one included. Past it the oldest daily ones go first; the last
/// [VERSIONS_KEPT] take a third of it at most.
const MAX_HISTORY: i64 = 1024 * 1024;
/// A token issued up to this many seconds after a deletion is still refused: the two services' clocks may differ.
const DELETION_MARGIN_S: i64 = 5;

/// To delete a box, or to put a deleted one back over another: the person signed in within ten minutes.
const JUST_SIGNED_IN_S: i64 = 600;
/// To ask for approval, or to make a first box: within the hour, because a request that expired is asked again.
const NEWLY_SIGNED_IN_S: i64 = 3_600;
/// Deleted boxes kept for one person: the first one, and of all of them those that were in use longest. So making and
/// deleting boxes cannot push out the real one, however young it was.
const DELETED_KEPT: i64 = 3;

const MIGRATIONS: &[(i32, &str)] = &[(1, include_str!("../migrations/0001_boxes.sql")), (2, include_str!("../migrations/0002_deleted_boxes.sql"))];

#[derive(Debug, PartialEq)]
pub enum Refusal {
    NoBox,
    NotFound,
    NotAWriter,
    /// The recovery key's writer changes only in a write it signed itself.
    RecoveryKeyOnly,
    /// Only for someone who signed in a moment ago.
    SignInAgain,
    Changed,
    Deleted,
    ApprovalWaiting,
    AlreadyAnswered,
    /// Seconds until it is worth asking again.
    Blocked(i64),
    SlowDown(i64),
    /// The database failed; already logged, without its details.
    Unavailable,
}

/// Only the kind of error and the SQLSTATE: a database error's text can quote the values it was given.
impl From<tokio_postgres::Error> for Refusal {
    fn from(e: tokio_postgres::Error) -> Refusal {
        eprintln!("database: {}", e.code().map(|c| c.code()).unwrap_or("connection failed"));
        Refusal::Unavailable
    }
}

pub struct Write {
    pub previous: Option<Vec<u8>>,
    pub body: Vec<u8>,
    pub writers: Vec<Vec<u8>>,
    pub recovery_writer: Option<Vec<u8>>,
    /// The key that signed the request.
    pub signer: Vec<u8>,
}

pub fn pool(url: &str, size: usize) -> Result<Pool, String> {
    let mut config: tokio_postgres::Config = url.parse().map_err(|_| "the database URL cannot be read")?;
    config.application_name("bridgey-accounts");
    config.connect_timeout(std::time::Duration::from_secs(5));
    // A request never waits long for another one of the same person.
    config.options("-c lock_timeout=5s -c statement_timeout=10s -c idle_in_transaction_session_timeout=15s");
    let manager = Manager::from_config(config, NoTls, ManagerConfig { recycling_method: RecyclingMethod::Fast });
    Pool::builder(manager)
        .max_size(size)
        .runtime(deadpool_postgres::Runtime::Tokio1)
        .wait_timeout(Some(std::time::Duration::from_secs(5)))
        .create_timeout(Some(std::time::Duration::from_secs(5)))
        .build()
        .map_err(|_| "no database pool".into())
}

pub async fn migrate(client: &mut Client) -> Result<(), tokio_postgres::Error> {
    let tx = client.transaction().await?;
    tx.execute("select pg_advisory_xact_lock(7265616363)", &[]).await?;
    tx.batch_execute("create table if not exists schema_migration (id integer primary key, applied_at timestamptz not null default now())").await?;
    for (id, sql) in MIGRATIONS {
        if tx.query_opt("select 1 from schema_migration where id = $1", &[id]).await?.is_none() {
            tx.batch_execute(sql).await?;
            tx.execute("insert into schema_migration (id) values ($1)", &[id]).await?;
        }
    }
    tx.commit().await
}

fn random_id() -> Result<Vec<u8>, Refusal> {
    let mut id = vec![0u8; 16];
    SystemRandom::new().fill(&mut id).map_err(|_| Refusal::Unavailable)?;
    Ok(id)
}

fn hash(subject: &str) -> Vec<u8> {
    digest(&SHA256, subject.as_bytes()).as_ref().to_vec()
}

/// Held until the transaction ends. It works before the account exists, unlike a row lock.
async fn lock(tx: &Transaction<'_>, subject: &str) -> Result<(), Refusal> {
    tx.execute("select pg_advisory_xact_lock(hashtextextended($1, 0))", &[&subject]).await?;
    Ok(())
}

/// Refuses a token from before the person's data was deleted, so a device that has not heard cannot bring it back.
async fn refuse_deleted(client: &impl GenericClient, person: &Person) -> Result<(), Refusal> {
    let row = client
        .query_opt("select 1 from deletion where subject_hash = $1 and extract(epoch from deleted_at) + $2::bigint >= $3::bigint", &[&hash(&person.subject), &DELETION_MARGIN_S, &person.issued_at])
        .await?;
    row.map_or(Ok(()), |_| Err(Refusal::Deleted))
}

/// Whether this key may write the box now. It is how a device shows that it was not removed.
async fn listed(client: &impl GenericClient, subject: &str, key: Option<&[u8]>) -> Result<bool, Refusal> {
    let Some(key) = key else { return Ok(false) };
    Ok(client.query_opt("select 1 from writer where subject = $1 and key = $2", &[&subject, &key]).await?.is_some())
}

/// Every call starts here: is the token newer than any deletion, and the account is in use today.
pub async fn arrive(client: &Client, person: &Person) -> Result<(), Refusal> {
    refuse_deleted(client, person).await?;
    client
        .execute(
            "update account set last_used_on = current_date, notices = 0, last_notice_on = null
             where subject = $1 and (last_used_on < current_date or notices > 0)",
            &[&person.subject],
        )
        .await?;
    Ok(())
}

// region The box

const BOX: &str = "select b.revision, (extract(epoch from b.written_at) * 1000)::bigint, b.body, b.replaced_at is null from box_version b where b.subject = $1";

async fn box_json(client: &impl GenericClient, subject: &str, row: tokio_postgres::Row) -> Result<Value, Refusal> {
    // The keys belong to the current box; an old version is only for reading.
    let (mut writers, mut recovery) = (Vec::new(), None);
    if row.get::<_, bool>(3) {
        for writer in client.query("select key, recovery from writer where subject = $1 order by key", &[&subject]).await? {
            let key = crate::encode(writer.get(0));
            if writer.get(1) {
                recovery = Some(key);
            } else {
                writers.push(key);
            }
        }
    }
    Ok(json!({
        "revision": crate::encode(row.get(0)),
        "writtenAt": row.get::<_, i64>(1),
        "box": crate::encode(row.get(2)),
        "writers": writers,
        "recoveryWriter": recovery,
    }))
}

pub async fn read_box(client: &mut Client, subject: &str) -> Result<Value, Refusal> {
    // One snapshot, so the keys are the ones written with this box.
    let tx = client.build_transaction().read_only(true).isolation_level(tokio_postgres::IsolationLevel::RepeatableRead).start().await?;
    let row = tx.query_opt(&format!("{BOX} and b.replaced_at is null"), &[&subject]).await?.ok_or(Refusal::NoBox)?;
    box_json(&tx, subject, row).await
}

pub async fn versions(client: &Client, subject: &str) -> Result<Value, Refusal> {
    let rows = client
        .query(
            "select revision, (extract(epoch from written_at) * 1000)::bigint, octet_length(body) from box_version
             where subject = $1 order by position desc",
            &[&subject],
        )
        .await?;
    let list: Vec<Value> =
        rows.iter().map(|r| json!({ "revision": crate::encode(r.get(0)), "writtenAt": r.get::<_, i64>(1), "bytes": r.get::<_, i32>(2) })).collect();
    Ok(json!({ "versions": list }))
}

pub async fn read_version(client: &mut Client, subject: &str, revision: &[u8]) -> Result<Value, Refusal> {
    let tx = client.build_transaction().read_only(true).isolation_level(tokio_postgres::IsolationLevel::RepeatableRead).start().await?;
    let row = tx.query_opt(&format!("{BOX} and b.revision = $2"), &[&subject, &revision]).await?.ok_or(Refusal::NotFound)?;
    box_json(&tx, subject, row).await
}

/// Replaces the box and the keys that may write it, if the box is still the one the writer read.
pub async fn write_box(client: &mut Client, person: &Person, write: &Write) -> Result<Value, Refusal> {
    let subject = &person.subject;
    let tx = client.transaction().await?;
    lock(&tx, subject).await?;
    // Again, under the lock: the deletion may have come after the check on arrival.
    refuse_deleted(&tx, person).await?;
    let current: Option<Vec<u8>> = tx.query_opt("select revision from box_version where subject = $1 and replaced_at is null", &[&subject]).await?.map(|r| r.get(0));
    match (&current, &write.previous) {
        (None, None) => {
            if !write.writers.contains(&write.signer) && write.recovery_writer.as_ref() != Some(&write.signer) {
                return Err(Refusal::NotAWriter);
            }
            // A removed device is still signed in: it must not take the place of a box that was just deleted.
            let known = tx.query_opt("select 1 from deleted_box b join deleted_writer w on w.box = b.id where b.subject = $1 and w.key = $2 limit 1", &[&subject, &write.signer]).await?;
            if known.is_none() && !person.signed_in_within(NEWLY_SIGNED_IN_S) {
                return Err(Refusal::SignInAgain);
            }
            tx.execute("insert into account (subject) values ($1)", &[&subject]).await?;
        }
        (Some(current), Some(previous)) => {
            if !listed(&tx, subject, Some(&write.signer)).await? {
                return Err(Refusal::NotAWriter);
            }
            if current != previous {
                return Err(Refusal::Changed);
            }
            // Otherwise a stolen device that is still listed could lock the owner's recovery key out.
            let recovery: Option<Vec<u8>> = tx.query_opt("select key from writer where subject = $1 and recovery", &[&subject]).await?.map(|r| r.get(0));
            if recovery.is_some() && recovery != write.recovery_writer && recovery.as_ref() != Some(&write.signer) {
                return Err(Refusal::RecoveryKeyOnly);
            }
        }
        _ => return Err(Refusal::Changed),
    }
    limit(&tx, subject, "write", WRITES_PER_HOUR).await?;
    tx.execute("update box_version set replaced_at = now() where subject = $1 and replaced_at is null", &[&subject]).await?;
    let revision = random_id()?;
    let row = tx
        .query_one(
            "insert into box_version (revision, subject, position, body)
             select $1, $2, coalesce(max(position), 0) + 1, $3 from box_version where subject = $2
             returning (extract(epoch from written_at) * 1000)::bigint",
            &[&revision, &subject, &write.body],
        )
        .await?;
    prune(&tx, subject).await?;
    tx.execute("delete from writer where subject = $1", &[&subject]).await?;
    tx.execute("insert into writer (subject, key) select $1, unnest($2::bytea[])", &[&subject, &write.writers]).await?;
    if let Some(key) = &write.recovery_writer {
        tx.execute("insert into writer (subject, key, recovery) values ($1, $2, true)", &[&subject, key]).await?;
    }
    tx.commit().await?;
    Ok(json!({ "revision": crate::encode(&revision), "writtenAt": row.get::<_, i64>(0) }))
}

/// Keeps the last boxes and the newest of each day (UTC), so quick changes cannot push out every older box. The 30
/// days are counted in [crate::upkeep::tidy].
async fn prune(tx: &Transaction<'_>, subject: &str) -> Result<(), Refusal> {
    tx.execute(
        "with ranked as (
             select revision, position, octet_length(body) as bytes, row_number() over (order by position desc) as age,
                 row_number() over (partition by (written_at at time zone 'UTC')::date order by position desc) as of_day
             from box_version where subject = $1
         ), kept as (
             select revision, age, sum(bytes) over (order by position desc) as total from ranked where age <= $2 or of_day = 1
         )
         delete from box_version where subject = $1 and revision not in (select revision from kept where age <= $2 or total <= $3)",
        &[&subject, &VERSIONS_KEPT, &MAX_HISTORY],
    )
    .await?;
    Ok(())
}

/// Counts one use against an hourly limit. Call it under the person's lock.
async fn limit(tx: &Transaction<'_>, subject: &str, kind: &str, most: i64) -> Result<(), Refusal> {
    let row = tx
        .query_one(
            "select count(*), coalesce(ceil(extract(epoch from min(at) + interval '1 hour' - now())), 0)::bigint
             from recent_use where subject = $1 and kind = $2 and at > now() - interval '1 hour'",
            &[&subject, &kind],
        )
        .await?;
    if row.get::<_, i64>(0) >= most {
        return Err(Refusal::SlowDown(row.get::<_, i64>(1).max(1)));
    }
    tx.execute("insert into recent_use (subject, kind) values ($1, $2)", &[&subject, &kind]).await?;
    Ok(())
}

// endregion

// region Approvals: the service passes an offer one way and a reply the other. It adds no device.

const APPROVAL: &str = "select id, state, offer, reply, (extract(epoch from created_at) * 1000)::bigint, (extract(epoch from expires_at) * 1000)::bigint
    from approval where subject = $1 and expires_at > now()";

fn approval_json(row: &tokio_postgres::Row) -> Value {
    json!({
        "id": crate::encode(row.get(0)),
        "state": row.get::<_, &str>(1),
        "offer": crate::encode(row.get(2)),
        "reply": row.get::<_, Option<&[u8]>>(3).map(crate::encode),
        "createdAt": row.get::<_, i64>(4),
        "expiresAt": row.get::<_, i64>(5),
    })
}

pub async fn ask(client: &mut Client, person: &Person, offer: &[u8]) -> Result<Value, Refusal> {
    let subject = &person.subject;
    if !person.signed_in_within(NEWLY_SIGNED_IN_S) {
        return Err(Refusal::SignInAgain);
    }
    let tx = client.transaction().await?;
    lock(&tx, subject).await?;
    let blocked = tx
        .query_opt("select ceil(extract(epoch from approvals_blocked_until - now()))::bigint from account where subject = $1", &[&subject])
        .await?
        .ok_or(Refusal::NoBox)?;
    if let Some(left) = blocked.get::<_, Option<i64>>(0).filter(|s| *s > 0) {
        return Err(Refusal::Blocked(left));
    }
    if tx.query_opt(&format!("{APPROVAL} and state = 'waiting'"), &[&subject]).await?.is_some() {
        return Err(Refusal::ApprovalWaiting);
    }
    limit(&tx, subject, "approval", APPROVALS_PER_HOUR).await?;
    let id = random_id()?;
    let row = tx
        .query_one(
            "insert into approval (id, subject, offer, asked_by, expires_at) values ($1, $2, $3, $4, now() + interval '15 minutes')
             returning (extract(epoch from expires_at) * 1000)::bigint",
            &[&id, &subject, &offer, &person.sign_in],
        )
        .await?;
    tx.commit().await?;
    Ok(json!({ "id": crate::encode(&id), "expiresAt": row.get::<_, i64>(0) }))
}

/// For a device that may answer. An offer is for the person's listed devices, not for everyone signed in.
pub async fn waiting(client: &Client, subject: &str, signer: Option<&[u8]>) -> Result<Value, Refusal> {
    if !listed(client, subject, signer).await? {
        return Err(Refusal::NotAWriter);
    }
    let rows = client.query(&format!("{APPROVAL} and state = 'waiting'"), &[&subject]).await?;
    Ok(json!({ "approvals": rows.iter().map(approval_json).collect::<Vec<_>>() }))
}

/// For the sign-in that asked, and no other.
pub async fn approval(client: &Client, person: &Person, id: &[u8]) -> Result<Value, Refusal> {
    let row = client.query_opt(&format!("{APPROVAL} and id = $2 and asked_by = $3"), &[&person.subject, &id, &person.sign_in]).await?;
    row.map(|r| approval_json(&r)).ok_or(Refusal::NotFound)
}

/// `reply` introduces the devices; without one the person said "Not me", which blocks new requests for a day. Only a
/// listed device settles a request: a removed one must not be able to keep new devices out.
pub async fn settle(client: &mut Client, person: &Person, signer: Option<&[u8]>, id: &[u8], reply: Option<&[u8]>) -> Result<(), Refusal> {
    let subject = &person.subject;
    let tx = client.transaction().await?;
    lock(&tx, subject).await?;
    if !listed(&tx, subject, signer).await? {
        return Err(Refusal::NotAWriter);
    }
    let state = if reply.is_some() { "answered" } else { "declined" };
    let settled = tx
        .execute(
            "update approval set state = $3, reply = $4 where subject = $1 and id = $2 and state = 'waiting' and expires_at > now()",
            &[&subject, &id, &state, &reply],
        )
        .await?;
    if settled == 0 {
        let known = tx.query_opt(&format!("{APPROVAL} and id = $2"), &[&subject, &id]).await?.is_some();
        return Err(if known { Refusal::AlreadyAnswered } else { Refusal::NotFound });
    }
    if reply.is_none() {
        tx.execute("update account set approvals_blocked_until = now() + interval '1 day' where subject = $1", &[&subject]).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn cancel(client: &Client, person: &Person, id: &[u8]) -> Result<(), Refusal> {
    client.execute("delete from approval where subject = $1 and id = $2 and state = 'waiting' and asked_by = $3", &[&person.subject, &id, &person.sign_in]).await?;
    Ok(())
}

// endregion

/// Everything held about one person, in one answer.
pub async fn export(client: &mut Client, subject: &str) -> Result<Value, Refusal> {
    let tx = client.build_transaction().read_only(true).isolation_level(tokio_postgres::IsolationLevel::RepeatableRead).start().await?;
    let account = tx
        .query_opt(
            "select (extract(epoch from created_at) * 1000)::bigint, last_used_on::text, (extract(epoch from approvals_blocked_until) * 1000)::bigint,
             notices, last_notice_on::text from account where subject = $1",
            &[&subject],
        )
        .await?;
    let writers = tx.query("select key, recovery from writer where subject = $1 order by key", &[&subject]).await?;
    let boxes = tx
        .query(
            "select revision, (extract(epoch from written_at) * 1000)::bigint, (extract(epoch from replaced_at) * 1000)::bigint, body
             from box_version where subject = $1 order by position desc",
            &[&subject],
        )
        .await?;
    // Expired requests too, while they are still here.
    let approvals = tx.query(&APPROVAL.replace(" and expires_at > now()", ""), &[&subject]).await?;
    let recent = tx.query("select kind, (extract(epoch from at) * 1000)::bigint from recent_use where subject = $1 order by at", &[&subject]).await?;
    let deleted_boxes = deleted_json(&tx, subject, true).await?;
    let deleted = tx.query_opt("select (extract(epoch from deleted_at) * 1000)::bigint from deletion where subject_hash = $1", &[&hash(subject)]).await?;
    Ok(json!({
        "subject": subject,
        "account": account.map(|r| json!({
            "createdAt": r.get::<_, i64>(0),
            "lastUsedOn": r.get::<_, &str>(1),
            "approvalsBlockedUntil": r.get::<_, Option<i64>>(2),
            "unusedNotices": r.get::<_, i16>(3),
            "lastNoticeOn": r.get::<_, Option<&str>>(4),
        })),
        "writers": writers.iter().map(|r| json!({ "key": crate::encode(r.get(0)), "recovery": r.get::<_, bool>(1) })).collect::<Vec<_>>(),
        "boxes": boxes.iter().map(version_json).collect::<Vec<_>>(),
        "deletedBoxes": deleted_boxes,
        "approvals": approvals.iter().map(approval_json).collect::<Vec<_>>(),
        "recentUse": recent.iter().map(|r| json!({ "kind": r.get::<_, &str>(0), "at": r.get::<_, i64>(1) })).collect::<Vec<_>>(),
        "previousDeletionAt": deleted.map(|r| r.get::<_, i64>(0)),
    }))
}

// region Deleting

/// Deletes everything about one person at once, deleted boxes included: their sign-in account is gone. The deletion is
/// remembered even when nothing was held here, because a device may still have a token that could make a new box.
pub async fn erase(client: &mut Client, subject: &str) -> Result<(), Refusal> {
    let tx = client.transaction().await?;
    lock(&tx, subject).await?;
    tx.execute("delete from account where subject = $1", &[&subject]).await?;
    tx.execute("delete from deleted_box where subject = $1", &[&subject]).await?;
    remember_deletion(&tx, subject).await?;
    tx.commit().await?;
    Ok(())
}

async fn remember_deletion(tx: &Transaction<'_>, subject: &str) -> Result<(), Refusal> {
    tx.execute("insert into deletion (subject_hash) values ($1) on conflict (subject_hash) do update set deleted_at = now()", &[&hash(subject)]).await?;
    Ok(())
}

/// Deletes the box and keeps it for 7 days. By a listed device, for the box it has seen (`signed`: its key and that
/// revision), or by someone who has just signed in.
pub async fn delete_box(client: &mut Client, person: &Person, signed: Option<(&[u8], &[u8])>) -> Result<(), Refusal> {
    let subject = &person.subject;
    let tx = client.transaction().await?;
    lock(&tx, subject).await?;
    let Some(current) = tx.query_opt("select revision from box_version where subject = $1 and replaced_at is null", &[&subject]).await? else {
        return Ok(());
    };
    if !person.signed_in_within(JUST_SIGNED_IN_S) {
        let Some((key, revision)) = signed else { return Err(Refusal::SignInAgain) };
        if !listed(&tx, subject, Some(key)).await? {
            return Err(Refusal::NotAWriter);
        }
        if current.get::<_, &[u8]>(0) != revision {
            return Err(Refusal::Changed);
        }
    }
    set_aside(&tx, subject).await?;
    remember_deletion(&tx, subject).await?;
    tx.commit().await?;
    Ok(())
}

/// Moves the current box, its versions and its keys to the deleted ones.
async fn set_aside(tx: &Transaction<'_>, subject: &str) -> Result<(), Refusal> {
    let row = tx.query_one("insert into deleted_box (subject, created_at) select subject, created_at from account where subject = $1 returning id", &[&subject]).await?;
    let id: i64 = row.get(0);
    tx.execute("insert into deleted_writer (box, key, recovery) select $1, key, recovery from writer where subject = $2", &[&id, &subject]).await?;
    tx.execute(
        "insert into deleted_version (revision, box, position, body, written_at, replaced_at)
         select revision, $1, position, body, written_at, replaced_at from box_version where subject = $2",
        &[&id, &subject],
    )
    .await?;
    tx.execute("delete from account where subject = $1", &[&subject]).await?;
    tx.execute(
        "delete from deleted_box where subject = $1 and id not in (
             (select id from deleted_box where subject = $1 and deleted_at > now() - interval '7 days' order by id limit 1)
             union (select id from deleted_box where subject = $1 order by deleted_at - created_at desc, id limit $2))",
        &[&subject, &DELETED_KEPT],
    )
    .await?;
    Ok(())
}

/// The deleted boxes that can still be put back, newest deletion first.
pub async fn deleted_boxes(client: &mut Client, subject: &str) -> Result<Value, Refusal> {
    let tx = client.build_transaction().read_only(true).isolation_level(tokio_postgres::IsolationLevel::RepeatableRead).start().await?;
    deleted_json(&tx, subject, false).await.map(|list| json!({ "boxes": list }))
}

async fn deleted_json(client: &impl GenericClient, subject: &str, versions: bool) -> Result<Vec<Value>, Refusal> {
    let boxes = client
        .query(
            "select id, (extract(epoch from created_at) * 1000)::bigint, (extract(epoch from deleted_at) * 1000)::bigint,
                 (extract(epoch from deleted_at + interval '7 days') * 1000)::bigint
             from deleted_box where subject = $1 and deleted_at > now() - interval '7 days' order by id desc",
            &[&subject],
        )
        .await?;
    let mut list = Vec::new();
    for row in boxes {
        let id: i64 = row.get(0);
        let (mut writers, mut recovery) = (Vec::new(), None);
        for writer in client.query("select key, recovery from deleted_writer where box = $1 order by key", &[&id]).await? {
            let key = crate::encode(writer.get(0));
            if writer.get(1) {
                recovery = Some(key);
            } else {
                writers.push(key);
            }
        }
        let bodies = client
            .query(
                "select revision, (extract(epoch from written_at) * 1000)::bigint, (extract(epoch from replaced_at) * 1000)::bigint, body
                 from deleted_version where box = $1 and (replaced_at is null or $2) order by position desc",
                &[&id, &versions],
            )
            .await?;
        let Some(current) = bodies.first() else { continue };
        let mut entry = json!({
            "revision": crate::encode(current.get(0)),
            "writtenAt": current.get::<_, i64>(1),
            "deletedAt": row.get::<_, i64>(2),
            "keptUntil": row.get::<_, i64>(3),
            "writers": writers,
            "recoveryWriter": recovery,
        });
        if versions {
            entry["createdAt"] = json!(row.get::<_, i64>(1));
            entry["boxes"] = bodies.iter().map(version_json).collect();
        } else {
            entry["box"] = json!(crate::encode(current.get(3)));
        }
        list.push(entry);
    }
    Ok(list)
}

/// Puts a deleted box back, with its versions and keys, for a key that box lists. If another box was made since, that
/// one is set aside in turn, and then the person must also have just signed in.
pub async fn put_back(client: &mut Client, person: &Person, signer: Option<&[u8]>, revision: &[u8]) -> Result<Value, Refusal> {
    let subject = &person.subject;
    let tx = client.transaction().await?;
    lock(&tx, subject).await?;
    let row = tx
        .query_opt(
            "select b.id, (extract(epoch from v.written_at) * 1000)::bigint from deleted_box b join deleted_version v on v.box = b.id
             where b.subject = $1 and v.revision = $2 and v.replaced_at is null and b.deleted_at > now() - interval '7 days'",
            &[&subject, &revision],
        )
        .await?
        .ok_or(Refusal::NotFound)?;
    let id: i64 = row.get(0);
    let signer = signer.ok_or(Refusal::NotAWriter)?;
    if tx.query_opt("select 1 from deleted_writer where box = $1 and key = $2", &[&id, &signer]).await?.is_none() {
        return Err(Refusal::NotAWriter);
    }
    let other = tx.query_opt("select 1 from account where subject = $1", &[&subject]).await?.is_some();
    if other && !person.signed_in_within(JUST_SIGNED_IN_S) {
        return Err(Refusal::SignInAgain);
    }
    // Out of the deleted ones first, so that setting the other aside cannot drop it.
    let created = tx.query_one("select created_at::text from deleted_box where id = $1", &[&id]).await?.get::<_, String>(0);
    tx.batch_execute("create temporary table back_writer (like deleted_writer) on commit drop; create temporary table back_version (like deleted_version) on commit drop").await?;
    tx.execute("insert into back_writer select * from deleted_writer where box = $1", &[&id]).await?;
    tx.execute("insert into back_version select * from deleted_version where box = $1", &[&id]).await?;
    tx.execute("delete from deleted_box where id = $1", &[&id]).await?;
    if other {
        set_aside(&tx, subject).await?;
    }
    tx.execute("insert into account (subject, created_at) values ($1, $2::text::timestamptz)", &[&subject, &created]).await?;
    tx.execute("insert into writer (subject, key, recovery) select $1, key, recovery from back_writer", &[&subject]).await?;
    tx.execute(
        "insert into box_version (revision, subject, position, body, written_at, replaced_at)
         select revision, $1, position, body, written_at, replaced_at from back_version",
        &[&subject],
    )
    .await?;
    // It is not deleted any more: restoring a backup must not delete it again.
    tx.execute("delete from deletion where subject_hash = $1", &[&hash(subject)]).await?;
    tx.commit().await?;
    Ok(json!({ "revision": crate::encode(revision), "writtenAt": row.get::<_, i64>(1) }))
}

fn version_json(row: &tokio_postgres::Row) -> Value {
    json!({
        "revision": crate::encode(row.get(0)),
        "writtenAt": row.get::<_, i64>(1),
        "replacedAt": row.get::<_, Option<i64>>(2),
        "box": crate::encode(row.get(3)),
    })
}

// endregion
