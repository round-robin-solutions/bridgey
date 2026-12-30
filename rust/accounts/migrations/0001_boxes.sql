-- One row per person who made a box. The subject is the sign-in service's ID for them; no name, address or IP is kept.
create table account (
    subject text primary key check (octet_length(subject) between 1 and 128),
    created_at timestamptz not null default now(),
    -- A day, not a time: enough to find unused accounts.
    last_used_on date not null default current_date,
    approvals_blocked_until timestamptz,
    -- Emails asked for about an unused account (0 to 2), and the day of the last one.
    notices smallint not null default 0 check (notices between 0 and 2),
    last_notice_on date
);

-- Public keys whose signature may replace the box. Replaced together with it.
create table writer (
    subject text not null references account on delete cascade,
    key bytea not null check (octet_length(key) in (32, 65)),
    recovery boolean not null default false,
    primary key (subject, key)
);
create unique index writer_one_recovery on writer (subject) where recovery;

create table box_version (
    revision bytea primary key check (octet_length(revision) = 16),
    subject text not null references account on delete cascade,
    position bigint not null,
    body bytea not null check (octet_length(body) between 1 and 65536),
    written_at timestamptz not null default now(),
    -- Null while this is the current box.
    replaced_at timestamptz,
    unique (subject, position)
);
create unique index box_version_one_current on box_version (subject) where replaced_at is null;
create index box_version_replaced on box_version (replaced_at) where replaced_at is not null;

-- A new device asking to be introduced. The offer and the reply are passed on unread.
create table approval (
    id bytea primary key check (octet_length(id) = 16),
    subject text not null references account on delete cascade,
    offer bytea not null check (octet_length(offer) between 1 and 4096),
    reply bytea check (octet_length(reply) between 1 and 4096),
    state text not null default 'waiting' check (state in ('waiting', 'answered', 'declined')),
    created_at timestamptz not null default now(),
    expires_at timestamptz not null
);
create index approval_subject on approval (subject);
create index approval_expires on approval (expires_at);

-- When the last hour's writes and requests happened, for the hourly limits.
create table recent_use (
    subject text not null references account on delete cascade,
    kind text not null check (kind in ('write', 'approval')),
    at timestamptz not null default now()
);
create index recent_use_subject on recent_use (subject, kind);
create index recent_use_at on recent_use (at);

-- SHA-256 of a deleted person's subject. Refuses tokens issued before the deletion, and lets a restored backup delete
-- them again. Removed once the last backup that could hold them is gone.
create table deletion (
    subject_hash bytea primary key check (octet_length(subject_hash) = 32),
    deleted_at timestamptz not null default now()
);
