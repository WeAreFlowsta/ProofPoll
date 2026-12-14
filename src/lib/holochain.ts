/**
 * Holochain zome call helpers for ProofPoll.
 *
 * Thin wrappers around Tauri invoke() — all zome calls go through the Rust
 * backend. No @holochain/client in the frontend.
 *
 * ## For forking developers
 *
 * This file has four sections:
 *   1. **App types + functions** (top) — Poll, Vote, Flag types and their
 *      invoke() wrappers. Replace these with your own data model.
 *   2. **Identity linking** — Flowsta integration. Keep as-is.
 *   3. **Flagging** — Community moderation. Keep or adapt.
 *   4. **Migration status** — DNA version upgrade tracking. Keep as-is.
 *
 * Each function is a one-liner that calls the matching Tauri command in
 * `src-tauri/src/commands.rs`. Add/remove functions as you add/remove commands.
 */

import { invoke } from "@tauri-apps/api/core";
import { requestBackupSoon } from "./backup";

// ── App-specific types (replace with your data model) ─────────────────

export type PollType = "Anonymous" | "Public";

export interface Poll {
  title: string;
  description: string;
  options: string[];
  created_at: number;
  closes_at: number | null;
  /** "Anonymous" or "Public". Null for pre-v1.2 polls (treated as Anonymous). */
  poll_type: PollType | null;
}

/** The ProofPoll network a poll lives on. */
export type DnaVersion = "1.0" | "1.1" | "1.2" | "1.3" | "1.4" | "1.5";

export interface PollListItem {
  hash: string;
  poll: Poll;
  author: string;
  /** Which DHT this poll lives on. Pass back to castVote and getPollVotes. */
  dna_version: DnaVersion;
}

export interface PollDetail {
  /** The poll this is: the hash asked for, or the copy on the active
   *  network an older hash opens. Use it for votes, flags and delete. */
  hash: string;
  poll: Poll;
  author: string;
  /** Which DHT this poll lives on. Pass back to castVote and getPollVotes. */
  dna_version: DnaVersion;
}

export interface VoteData {
  vote: { hash: string; poll_action_hash: string; option_index: number };
  author: string;
  /** Set on public v1.2 polls. Null otherwise. */
  display_name: string | null;
  /** Set on public v1.2 polls. Null otherwise. */
  profile_picture: string | null;
}

// ── App-specific operations (replace with your invoke() wrappers) ─────

// Every successful DHT write schedules a debounced Vault backup - the
// getData-based auto-backup has no write hook of its own, so without this a
// new poll wouldn't reach the user's Vault until the next launch or hourly
// tick (see lib/backup.ts). Forks: route new writes through wrappers here
// and wrap them the same way.
async function backedUp<T>(write: Promise<T>): Promise<T> {
  const result = await write;
  requestBackupSoon();
  return result;
}

export async function createPoll(input: {
  title: string;
  description: string;
  options: string[];
  closes_at: number | null;
  poll_type: PollType;
}): Promise<string> {
  // Tauri v2 maps camelCase from JS → snake_case in Rust, so we must send
  // camelCase keys even though the TypeScript interface uses snake_case.
  return backedUp(
    invoke<string>("create_poll", {
      title: input.title,
      description: input.description,
      options: input.options,
      closesAt: input.closes_at,
      pollType: input.poll_type,
    }),
  );
}

export async function getPoll(actionHash: string): Promise<PollDetail | null> {
  return invoke<PollDetail | null>("get_poll", { actionHash });
}

export async function getAllPolls(): Promise<PollListItem[]> {
  return invoke<PollListItem[]>("get_all_polls");
}

export async function deletePoll(actionHash: string): Promise<string> {
  return backedUp(invoke<string>("delete_poll", { actionHash }));
}

export async function castVote(
  pollActionHash: string,
  optionIndex: number,
  dnaVersion: DnaVersion,
  pollType?: PollType,
): Promise<string> {
  return backedUp(
    invoke<string>("cast_vote", {
      pollActionHash,
      optionIndex,
      dnaVersion,
      pollType: pollType ?? null,
    }),
  );
}

export async function getPollVotes(
  pollActionHash: string,
  dnaVersion: DnaVersion,
): Promise<VoteData[]> {
  return invoke<VoteData[]>("get_poll_votes", {
    pollActionHash,
    dnaVersion,
  });
}

// ── Profile cache (Flowsta infrastructure — keep as-is) ───────────────
//
// Caches the user's display name and profile picture locally so the app
// works without the Flowsta Vault running. The Vault is only needed for
// the initial identity linking ceremony. See layout.tsx for the load/save flow.

export interface CachedProfile {
  display_name: string | null;
  profile_picture: string | null;
}

export async function getCachedProfile(): Promise<CachedProfile | null> {
  return invoke<CachedProfile | null>("get_cached_profile");
}

export async function saveProfileCache(
  displayName: string | null,
  profilePicture: string | null,
): Promise<void> {
  return invoke<void>("save_profile_cache", {
    displayName,
    profilePicture,
  });
}

// ── Identity linking (Flowsta infrastructure — keep as-is) ────────────

export interface IdentityLinkData {
  vault_agent_pub_key: string;
  entry_action_hash: string;
  linked_at: number;
}

export async function commitIdentityLink(
  vaultAgentPubKey: string,
  vaultSignature: string,
): Promise<string> {
  return backedUp(
    invoke<string>("commit_identity_link", {
      vaultAgentPubKey,
      vaultSignature,
    }),
  );
}

export async function getLinkedAgents(
  agentPubKey: string,
): Promise<string[]> {
  return invoke<string[]>("get_linked_agents", {
    agentPubKey,
  });
}

/**
 * Whether the active network (v1.5) links this key to the identity this
 * install is signed in with, by a link made there or one carried there for
 * this key. Rejects while that network does not answer.
 */
export async function identityLinkedOnActive(
  agentPubKey: string,
): Promise<boolean> {
  return invoke<boolean>("identity_linked_on_active", {
    agentPubKey,
  });
}

export async function getIdentityLink(): Promise<IdentityLinkData | null> {
  return invoke<IdentityLinkData | null>("get_identity_link");
}

/**
 * The set of Holochain agent keys that all belong to THIS user — used to
 * recognise the user's own polls/votes/flags regardless of which device or
 * install authored them.
 *
 * Why a set, not a single key: ProofPoll generates a fresh conductor agent
 * key on every install. The user's stable identity is their Flowsta Vault
 * agent; each install links its local agent to that Vault agent via an
 * IsSamePerson attestation. `get_linked_agents(vaultAgent)` therefore returns
 * every ProofPoll agent the user has ever linked (this is a designed-in query
 * — the agent-linking zome indexes the link from the Vault agent's pubkey too).
 *
 * IMPORTANT: this is for RECOGNITION (read) only. Mutating an entry
 * (delete a poll, remove a flag) is still bound to the CURRENT local agent —
 * Holochain only lets the original author update/delete, so a different linked
 * agent cannot. Use the local agent directly for those gates, not this set.
 *
 * Best-effort: if the user has never linked (fresh, not signed in) or the
 * Vault link isn't available, the set is just the local agent.
 */
export async function loadMyAgentSet(
  localAgent: string | null,
): Promise<Set<string>> {
  try {
    // Single Rust round-trip: local agent ∪ agents linked to our Vault
    // identity. The whole lookup (and its result) is logged to proofpoll.log
    // by the `get_my_agent_set` command, so recognition is verifiable.
    const agents = await invoke<string[]>("get_my_agent_set", { localAgent });
    return new Set(agents);
  } catch {
    // Conductor not ready / offline — fall back to the local agent only.
    return new Set(localAgent ? [localAgent] : []);
  }
}

export async function revokeIdentityLink(): Promise<void> {
  // No backedUp here: revoking also tears down the confirmed identity, so a
  // scheduled backup would only fire into a refusal.
  return invoke<void>("revoke_identity_link");
}

// ── Agent-seed escrow (authorship survives machine death) ─────────────

export interface SeedEscrowReport {
  /** "synced" | "conflict" | "legacy" | "local_unreadable" */
  state: "synced" | "conflict" | "legacy" | "local_unreadable";
  local_seed_present: boolean;
  /** An adopt/re-key committed and the user hasn't signed back in yet. */
  relink_pending: boolean;
}

/**
 * The seed escrowed in the person's Vault backup of this app, or null when
 * the Vault holds no backup or one without a seed. The Rust side reads it,
 * the same way its backup gate and the restore do, so the Identity page
 * and the gate always judge the same backup. Rejects when the Vault is not
 * open as the identity signed in here, or the backup cannot be read.
 */
export async function getEscrowedSeed(clientId: string): Promise<string | null> {
  return invoke<string | null>("get_escrowed_seed", { clientId });
}

/**
 * Compare the seed escrowed in the Vault backup (`getEscrowedSeed`) against
 * this install's. Pass null when the backup is absent or carries no seed.
 */
export async function getSeedEscrowState(
  escrowedSeedHex: string | null,
): Promise<SeedEscrowReport> {
  return invoke<SeedEscrowReport>("get_seed_escrow_state", {
    escrowedSeedHex,
  });
}

/**
 * Step 1 of the restore story: adopt the escrowed seed so this device
 * continues as the SAME agent. The Rust side reads the backup again (with
 * this app's client id) to see whether the key's chain must be rebuilt from
 * the network at the next start. Restarts the app on success (this promise
 * only settles on failure, or in dev builds where the app exits instead).
 */
export async function adoptEscrowedSeed(seedHex: string, clientId: string): Promise<void> {
  return invoke<void>("adopt_escrowed_seed", {
    seedHex,
    acceptDataLoss: true,
    clientId,
  });
}

/**
 * One-time re-key for installs whose agent predates the app-held seed.
 * Restarts the app on success.
 */
export async function rekeyDeviceAgent(): Promise<void> {
  return invoke<void>("rekey_device_agent", { acceptNewKey: true });
}

// ── Flagging (community moderation — keep or adapt) ───────────────────

export type FlagReason = "Spam" | "Misleading" | "OffTopic" | "Inappropriate";

export interface FlagData {
  hash: string;
  flag: { poll_action_hash: string; reason: string; created_at: number };
  author: string;
}

// Flags live on the poll's own network: pass the poll's dna_version.
export async function flagPoll(
  pollActionHash: string,
  reason: FlagReason,
  dnaVersion: string,
): Promise<string> {
  return backedUp(invoke<string>("flag_poll", { pollActionHash, reason, dnaVersion }));
}

export async function getPollFlags(
  pollActionHash: string,
  dnaVersion: string,
): Promise<FlagData[]> {
  return invoke<FlagData[]>("get_poll_flags", { pollActionHash, dnaVersion });
}

export async function removeFlag(flagActionHash: string, dnaVersion: string): Promise<string> {
  return backedUp(invoke<string>("remove_flag", { flagActionHash, dnaVersion }));
}

export async function getFlagThreshold(): Promise<number> {
  return invoke<number>("get_flag_threshold");
}

// ── Migration status (infrastructure — keep as-is) ────────────────────

export interface MigrationState {
  status: "NotStarted" | "InProgress" | "Complete" | { Error: string };
  polls_migrated: { old_hash: string; new_hash: string; title: string }[];
  votes_pending: {
    source_poll_hash: string;
    option_index: number;
    poll_title: string;
    retry_count: number;
    closes_at?: number | null;
  }[];
  votes_migrated: {
    old_poll_hash: string;
    new_poll_hash: string;
    option_index: number;
  }[];
}

export async function getMigrationStatus(): Promise<MigrationState> {
  return invoke<MigrationState>("get_migration_status");
}

// ── Encrypted entries (v1.3) ──────────────────────────────────────────

export interface DraftPollItem {
  hash: string;
  title: string;
  description: string;
  options: string[];
  closes_at: number | null;
  poll_type: string;
  created_at: number;
}

export async function saveVoteRationale(
  voteActionHash: string,
  rationaleText: string,
): Promise<string> {
  return backedUp(
    invoke<string>("save_vote_rationale", {
      voteActionHash,
      rationaleText,
    }),
  );
}

export async function getVoteRationale(
  voteActionHash: string,
): Promise<string | null> {
  return invoke<string | null>("get_vote_rationale", { voteActionHash });
}

export async function saveDraftPoll(input: {
  title: string;
  description: string;
  options: string[];
  closes_at: number | null;
  poll_type: PollType;
}): Promise<string> {
  return backedUp(
    invoke<string>("save_draft_poll", {
      title: input.title,
      description: input.description,
      options: input.options,
      closesAt: input.closes_at,
      pollType: input.poll_type,
    }),
  );
}

export async function getMyDrafts(): Promise<DraftPollItem[]> {
  return invoke<DraftPollItem[]>("get_my_drafts");
}

export async function publishDraft(draftActionHash: string): Promise<string> {
  return backedUp(invoke<string>("publish_draft", { draftActionHash }));
}

export async function deleteDraft(draftActionHash: string): Promise<string> {
  return backedUp(invoke<string>("delete_draft", { draftActionHash }));
}

// ── A team's polls ────────────────────────────────────────────────────
//
// People make a team in Flowsta Vault and add this app to it. Each team
// has its own network of this app, and the person's Vault says who in it
// may create a poll and who may vote (src-tauri/src/polls/team.rs).

export interface TeamItem {
  team: string;
  title: string;
  ended: boolean;
  /** The person's roles, in the team's own words. */
  roles: string[];
  can_create: boolean;
  can_vote: boolean;
}

export interface TeamPoll {
  hash: string;
  poll: Poll;
  author: string;
  author_identity: string;
}

export interface TeamVote {
  hash: string;
  option_index: number;
  voter: string;
  voter_identity: string;
}

/** The person's teams that use this app. The first time, the Vault asks them. */
export async function teamList(): Promise<TeamItem[]> {
  return invoke<TeamItem[]>("team_list");
}

export async function teamPolls(
  team: string,
): Promise<{ polls: TeamPoll[]; set_aside: number }> {
  return invoke("team_polls", { team });
}

export async function teamCreatePoll(
  team: string,
  title: string,
  description: string,
  options: string[],
  closesAt: number | null,
): Promise<string> {
  return invoke<string>("team_create_poll", {
    team,
    title,
    description,
    options,
    closesAt,
  });
}

export async function teamVote(
  team: string,
  poll: string,
  optionIndex: number,
): Promise<string> {
  return invoke<string>("team_vote", { team, poll, optionIndex });
}

export async function teamVotes(
  team: string,
  poll: string,
): Promise<{ votes: TeamVote[]; set_aside: number }> {
  return invoke("team_votes", { team, poll });
}

/** How many votes each option has, from the votes that count. */
export function tally(options: string[], votes: TeamVote[]): number[] {
  const counts = options.map(() => 0);
  for (const vote of votes) {
    if (vote.option_index >= 0 && vote.option_index < counts.length)
      counts[vote.option_index] += 1;
  }
  return counts;
}
