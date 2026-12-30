//! What happens without anyone asking: old rows go, and accounts unused for 24 months go after two emails.

use crate::api::App;
use crate::config::SignIn;
use crate::signin::Answer;
use crate::store::{self, Refusal};
use std::sync::Arc;
use std::time::Duration;
use tokio_postgres::Client;

/// Days between the first email, the second and the deletion.
const NOTICE_GAP_DAYS: i32 = 30;
/// Emails and deletions of unused accounts in one hourly round.
const PER_ROUND: i64 = 20;

pub async fn run(app: Arc<App>, sign_in: Option<SignIn>) {
    if sign_in.is_none() {
        eprintln!("no sign-in service configured: unused accounts are kept");
    }
    let mut minute = tokio::time::interval(Duration::from_secs(60));
    let mut round = 0u32;
    loop {
        minute.tick().await;
        app.addresses.forget_idle();
        if let Ok(mut client) = app.client().await {
            let _ = tidy(&client).await;
            if let Some(sign_in) = sign_in.as_ref().filter(|_| round % 60 == 0) {
                if let Err(e) = unused(&mut client, sign_in).await {
                    eprintln!("unused accounts: {e}; trying again in an hour");
                }
            }
        }
        round = round.wrapping_add(1);
    }
}

pub async fn tidy(client: &Client) -> Result<(), Refusal> {
    client
        .batch_execute(
            "delete from approval where expires_at <= now();
             delete from recent_use where at <= now() - interval '1 hour';
             delete from box_version where replaced_at <= now() - interval '30 days';
             delete from deletion where deleted_at <= now() - interval '15 days';",
        )
        .await?;
    Ok(())
}

/// What an unused account is due: the next email, or deletion once both were sent. Using the account resets it.
const DUE: &str = "last_used_on <= current_date - interval '24 months' and (notices = 0 or last_notice_on <= current_date - $1::integer)";

pub async fn unused(client: &mut Client, sign_in: &SignIn) -> Result<(), String> {
    let failed = |_: Refusal| "database".to_string();
    let rows = client
        .query(&format!("select subject from account where {DUE} order by last_used_on, subject limit $2"), &[&NOTICE_GAP_DAYS, &PER_ROUND])
        .await
        .map_err(|e| failed(e.into()))?;
    for row in rows {
        let subject: String = row.get(0);
        // Read again: the person may have come back while the others were handled.
        let due = client
            .query_opt(
                &format!("select notices, (current_date + $1::integer * (2 - notices))::text from account where subject = $2 and {DUE}"),
                &[&NOTICE_GAP_DAYS, &subject],
            )
            .await
            .map_err(|e| failed(e.into()))?;
        let Some(due) = due else { continue };
        let (notices, delete_on): (i16, String) = (due.get(0), due.get(1));
        let answer = if notices < 2 { sign_in.unused_notice(&subject, notices + 1, &delete_on).await? } else { sign_in.delete_unused(&subject).await? };
        if answer == Answer::NotFound && !sign_in.is_gone(&subject).await? {
            return Err("the sign-in service has no route for unused accounts".into());
        }
        if notices == 2 || answer == Answer::NotFound {
            store::delete(client, &subject, true).await.map_err(failed)?;
            continue;
        }
        client
            .execute(
                &format!("update account set notices = notices + 1, last_notice_on = current_date where subject = $2 and notices = $3 and {DUE}"),
                &[&NOTICE_GAP_DAYS, &subject, &notices],
            )
            .await
            .map_err(|e| failed(e.into()))?;
    }
    Ok(())
}

/// After a backup is restored: deletes again everyone deleted since it was made. Returns how many went.
pub async fn after_restore(client: &mut Client, sign_in: &SignIn) -> Result<u64, String> {
    let failed = |_: Refusal| "database".to_string();
    let mut gone = client
        .execute("delete from account a using deletion d where d.subject_hash = sha256(convert_to(a.subject, 'UTF8')) and a.created_at <= d.deleted_at", &[])
        .await
        .map_err(|e| failed(e.into()))?;
    let subjects = client.query("select subject from account order by subject", &[]).await.map_err(|e| failed(e.into()))?;
    for row in subjects {
        let subject: String = row.get(0);
        if sign_in.is_gone(&subject).await? {
            store::delete(client, &subject, true).await.map_err(failed)?;
            gone += 1;
        }
    }
    Ok(gone)
}
