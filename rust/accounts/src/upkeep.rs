//! What happens without anyone asking: old rows go, and the sign-in service is told of accounts unused for 24 months.
//! It emails them twice and deletes them on the day, then deletes the box here as for any deletion.

use crate::api::App;
use crate::config::SignIn;
use crate::signin::{Notice, Scope};
use crate::store::{self, Refusal};
use std::sync::Arc;
use std::time::Duration;
use tokio_postgres::Client;

/// Days between the first email, the second and the deletion they name.
const NOTICE_GAP_DAYS: i32 = 30;
/// Unused accounts handled in one hourly round.
const PER_ROUND: i64 = 20;

/// `checked`: the sign-in token was found to be the narrow one.
pub async fn run(app: Arc<App>, sign_in: Option<SignIn>, mut checked: bool) {
    if sign_in.is_none() {
        eprintln!("no sign-in service configured: nobody is told that their account is unused");
    }
    let mut minute = tokio::time::interval(Duration::from_secs(60));
    let mut round = 0u32;
    loop {
        minute.tick().await;
        app.addresses.forget_idle();
        // The sign-in service was away at the start: its token is checked before the first use instead. Every quarter
        // of an hour, because each check leaves a line in that service's security log.
        if let Some(sign_in) = sign_in.as_ref().filter(|_| !checked && round % 15 == 14) {
            checked = token_is_narrow(sign_in).await;
            if checked {
                round = 0;
            }
        }
        if let Ok(mut client) = app.client().await {
            let _ = tidy(&client).await;
            if let Some(sign_in) = sign_in.as_ref().filter(|_| checked && round % 60 == 0) {
                if let Err(e) = unused(&mut client, sign_in).await {
                    eprintln!("unused accounts: {e}; trying again in an hour");
                }
            }
        }
        round = round.wrapping_add(1);
    }
}

/// Ends the program when the token can do more than it should. False when the sign-in service could not be asked.
pub async fn token_is_narrow(sign_in: &SignIn) -> bool {
    match sign_in.scope().await {
        Ok(Scope::Narrow) => true,
        Ok(Scope::TooWide) => {
            eprintln!("BRIDGEY_ACCOUNTS_SIGNIN_TOKEN is the realm's own token, which can read addresses and manage accounts. Use the one made for this service.");
            std::process::exit(1)
        }
        Err(e) => {
            eprintln!("sign-in token not checked: {e}");
            false
        }
    }
}

pub async fn tidy(client: &Client) -> Result<(), Refusal> {
    client
        .batch_execute(
            "delete from approval where expires_at <= now();
             delete from recent_use where at <= now() - interval '1 hour';
             delete from box_version where replaced_at <= now() - interval '30 days';
             delete from deleted_box where deleted_at <= now() - interval '7 days';
             delete from deletion where deleted_at <= now() - interval '15 days';",
        )
        .await?;
    Ok(())
}

/// What an unused account is due: the next email, or a look at what became of it. Using the account resets it. The two
/// days are for the sign-in service's own record, which must be past 24 months too when it is asked.
const DUE: &str = "last_used_on < current_date - interval '24 months 2 days'
    and (notices = 0 or last_notice_on <= current_date - case when notices = 1 then $1::integer else $1::integer * 2 end)";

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
        let answer = if notices < 2 {
            sign_in.unused_notice(&subject, notices + 1, &delete_on).await?
        } else if sign_in.exists(&subject).await? {
            // The day named in the last email is a month past and the account is still there, so it was used.
            Notice::InUse
        } else {
            Notice::NoSuchUser
        };
        let change = match answer {
            Notice::NoSuchUser => {
                store::erase(client, &subject).await.map_err(failed)?;
                continue;
            }
            Notice::Sent => "notices = notices + 1, last_notice_on = current_date",
            Notice::InUse => "notices = 0, last_notice_on = null, last_used_on = current_date",
            Notice::FirstMissing => "notices = 0, last_notice_on = null",
        };
        client
            .execute(&format!("update account set {change} where subject = $2 and notices = $3 and {DUE}"), &[&NOTICE_GAP_DAYS, &subject, &notices])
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
    let subjects = client.query("select subject from account union select subject from deleted_box order by subject", &[]).await.map_err(|e| failed(e.into()))?;
    for row in subjects {
        let subject: String = row.get(0);
        if !sign_in.exists(&subject).await? {
            store::erase(client, &subject).await.map_err(failed)?;
            gone += 1;
        }
    }
    Ok(gone)
}
