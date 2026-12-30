-- A box deleted on its own is kept for 7 days, so that a device somebody else holds cannot destroy it. It goes at once
-- when the person deletes the account. No reference to `account`: that row is gone, or belongs to a newer box.
create table deleted_box (
    id bigint generated always as identity primary key,
    subject text not null check (octet_length(subject) between 1 and 128),
    created_at timestamptz not null,
    deleted_at timestamptz not null default now()
);
create index deleted_box_subject on deleted_box (subject);
create index deleted_box_deleted on deleted_box (deleted_at);

create table deleted_writer (
    box bigint not null references deleted_box on delete cascade,
    key bytea not null check (octet_length(key) in (32, 65)),
    recovery boolean not null,
    primary key (box, key)
);

create table deleted_version (
    revision bytea primary key check (octet_length(revision) = 16),
    box bigint not null references deleted_box on delete cascade,
    position bigint not null,
    body bytea not null check (octet_length(body) between 1 and 65536),
    written_at timestamptz not null,
    replaced_at timestamptz
);
create index deleted_version_box on deleted_version (box);

-- SHA-256 of the sign-in that asked, so that only it can follow or cancel its request. Requests last 15 minutes: the ones
-- from before this column are simply dropped.
delete from approval;
alter table approval add column asked_by bytea not null check (octet_length(asked_by) = 32);
