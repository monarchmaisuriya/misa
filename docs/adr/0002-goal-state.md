# 0002. Keep each goal and its pending review in the same sealed record

- Status: accepted
- Date: 2026-12-26
- Approval: local encrypted storage in scope, plan checked
- Supersedes: none
- Related records: [0001](0001-job-ids-are-never-reused.md), job identity
- Owner: engine goal storage
- Stakeholders: Mac users, chat and notification maintainers
- Review when: a 20-goal list exceeds one second on local disk or concurrent edits lose data

## Context

A launch goal needs a current task list and a reliable record of checks. The global note has no goal identity [verified: crates/misa-engine/src/goals.rs:9-36]. Chats have file identities, bounded turns and a separate lock [verified: crates/misa-engine/src/chat.rs:37,105-184]. Notification jobs alone do not own completion or review history [verified: crates/misa-engine/src/notifications.rs:58-91].

## Assumptions and unknowns

Assume one local writer application, tens of goals and modest text. Exercise concurrent requests and timed list reads in a temporary keyed data folder. No multi-device writers.

## Decision drivers

Preserve privacy and old files first. A late notification must have a current authorization to interrupt. Then minimize schema changes and dependencies. No new service, license or separate deployment.

## Options considered

|Driver|Sealed goal collection|New database tables|Keep shared text|
|---|---|---|---|
|Operation|Locked replacement per edit|Relational transactions|Rewrite one note|
|Isolation|One id per conversation|Foreign keys|All chats read it|
|Tradeoff|Whole file read/write|Migration and recovery burden|No reliable gates|
|Cost estimate|Hours, local disk only|Days, schema testing|No work|
|Fails when|Collection grows large|Mixed schema operations diverge|Two goals need separate context|
|Fit|Existing seal path|More change than needed|Cannot meet requirement|

## Decision

Engine stores tasks, evidence, status, observed file fingerprint, schedule and pending alert token together in new chats/objectives.json. Hold one file lock around read, validate and replace. Apply the same revision rule to background changes. The chat id is goal-<uuid> with a canonical lowercase goal UUID. The old chat reader skips this prefix. Keep shared and private memory in separate sealed text files. Do not store linked file bytes. Goal job payloads carry only goal id and opaque token. Construct generic text only after final claim. Older workers reject missing title and body [verified: crates/misa-engine/src/notifications.rs:58-67]. No dependency on recycling a job number.

## Consequences

One successful replacement commits the review and its updated schedule together. An interrupted queue handoff can resume from the saved token. A damaged collection blocks every goal. Whole-file updates cost more as it grows. A claimed alert can be lost on a crash. The review remains. Use the existing key and owner-only temporary replacement [verified: crates/misa-db/src/sealed.rs:124-169, crates/misa-engine/src/data_unlock.rs:53-56]. A power cut can lose the newest rename. Reconsider indexed storage at the review trigger.

## Transition

Add without backfill. No database changes. Old clients ignore the non-chat filename [verified: crates/misa-engine/src/chat.rs:187-198]. Never run versions concurrently. Before downgrade preserve the entire keyed data folder offline. Older clients lack goal locks on actions and can drop recall fields on save. Leave new chats untouched on downgrade, then upgrade to a corrected reader before editing. Do not discard side files. No removal of legacy data.

## How we will know it is followed

Test stale edits, restart after review, late delivery, keyed encryption and legacy chat listing. See [plan](../2026-12-26-1147_goal-followup_plan.md).
