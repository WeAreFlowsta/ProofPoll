//! A team's polls.
//!
//! People make a team in Flowsta Vault and add this app to it. The team's
//! agreement says who creates polls and who votes. Each team has its own
//! network of this app: the same bundle as the public polls, installed
//! under a network seed that only the members' Vaults can make, so the
//! team's polls reach its members and nobody else.
//!
//! ## For forking developers
//!
//! This file is the whole of "an app that works in teams":
//!
//! 1. [`team_list`] asks the Vault for the person's teams that use the app
//!    and what they may do in each (`flowsta_vault_client::teams::teams`).
//! 2. `open` asks for the team's space (`teams::space`) and installs one
//!    network for it (`flowsta_hc_lines` `install_team`). The person's
//!    identity link is written there again, so a vote counts for a person.
//! 3. Before anything someone else wrote is shown or counted, the app asks
//!    the person's own Vault whether its author is in the team and holds
//!    the power (`teams::check`). The team's network can be written to by
//!    anyone who holds its seed, and it cannot read the team's history:
//!    the Vault holds that history, signed, and reads it for the app.
//! 4. When someone is removed, the team's space moves: `generation` goes
//!    up and the seed is new. The app opens the new network and switches
//!    the earlier one off.

use crate::commands::*;
use crate::polls::*;
use flowsta_vault_client::teams;
use holochain_types::prelude::{ActionHash, AgentPubKey, Signature};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The parts of this app's powers in a team, as registered with Flowsta:
/// the full name is `app:<the app's id in teams>:<part>`.
const CREATE: &str = "polls:create";
const VOTE: &str = "polls:vote";

fn power(app: &str, part: &str) -> String {
    format!("app:{app}:{part}")
}

/// An identity as teams name it, from its key.
fn did_of(key: &str) -> String {
    format!("did:flowsta:{key}")
}

/// What it takes to open a team's network on the running 0.7 line.
#[derive(Clone)]
struct Line07 {
    admin_port: u16,
    app_port: u16,
    lair: lair_keystore_api_07::LairClient,
    agent: AgentPubKey,
    resource_dir: PathBuf,
}

/// A team's network, open.
#[derive(Clone)]
struct Open {
    generation: u32,
    client: crate::hc::AppClient,
    /// The app's id in teams.
    app: String,
    at: std::time::Instant,
}

static LINE: Mutex<Option<Line07>> = Mutex::new(None);
static OPEN: Mutex<Option<HashMap<String, Open>>> = Mutex::new(None);

/// How long an open network is used before the Vault is asked again
/// whether the team's space has moved.
const ASK_AGAIN_SECS: u64 = 60;

/// The 0.7 line came up: team networks are opened on it from here on.
/// Connections from an earlier start of the line are let go.
pub(crate) fn remember_line_07(admin_port: u16, app_port: u16, lair: lair_keystore_api_07::LairClient, agent: AgentPubKey, resource_dir: PathBuf) {
    *LINE.lock().unwrap() = Some(Line07 { admin_port, app_port, lair, agent, resource_dir });
    *OPEN.lock().unwrap() = None;
}

fn line() -> Result<Line07, String> {
    LINE.lock().unwrap().clone().ok_or_else(|| "Conductor not ready".to_string())
}

/// A team as the page lists it.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct TeamItem {
    pub team: String,
    pub title: String,
    pub ended: bool,
    /// The person's roles, in the team's own words: for showing.
    pub roles: Vec<String>,
    pub can_create: bool,
    pub can_vote: bool,
}

fn items(mine: &teams::Teams) -> Vec<TeamItem> {
    mine.teams
        .iter()
        .map(|team| TeamItem {
            team: team.team.clone(),
            title: team.title.clone(),
            ended: team.ended,
            roles: team.roles.clone(),
            can_create: team.can(&power(&mine.app, CREATE)),
            can_vote: team.can(&power(&mine.app, VOTE)),
        })
        .collect()
}

/// The person's teams that use this app, and what they may do in each.
/// The first time, the Vault asks the person whether the app may see them.
#[tauri::command]
pub async fn team_list(state: tauri::State<'_, Arc<AppState>>) -> Result<Vec<TeamItem>, String> {
    require_identity_link(&state).await?;
    let mine = teams::teams(crate::vault_probe::client()).await.map_err(|e| e.to_string())?;
    switch_off_others(&mine).await;
    Ok(items(&mine))
}

/// Networks of teams the Vault no longer gives (the person left or was
/// removed, or the team stopped using the app) are switched off. What
/// they hold stays on this device.
async fn switch_off_others(mine: &teams::Teams) {
    let Ok(line) = line() else { return };
    let Ok(networks) = crate::dna::team_networks_07(line.admin_port).await else { return };
    let tags: Vec<String> = mine.teams.iter().filter(|team| !team.ended).map(|team| flowsta_hc_lines::team::team_tag(&team.team)).collect();
    for network in networks.iter().filter(|network| network.enabled && !tags.contains(&network.tag)) {
        match crate::dna::switch_team_off_07(line.admin_port, &network.app_id).await {
            Ok(()) => log::info!("[teams] {} is switched off: the Vault no longer gives its team", network.app_id),
            Err(e) => log::warn!("[teams] {} was not switched off: {}", network.app_id, e),
        }
    }
    if let Some(open) = OPEN.lock().unwrap().as_mut() {
        open.retain(|team, _| mine.teams.iter().any(|one| &one.team == team && !one.ended));
    }
}

/// The team's network, opened when it is not: the Vault gives the team's
/// space, the network for its generation is installed or switched on, the
/// person's identity link is written there, and earlier generations are
/// switched off.
async fn open(state: &Arc<AppState>, team: &str) -> Result<Open, String> {
    let kept = OPEN.lock().unwrap().as_ref().and_then(|open| open.get(team).cloned());
    if let Some(open) = kept.as_ref().filter(|open| open.at.elapsed().as_secs() < ASK_AGAIN_SECS) {
        return Ok(open.clone());
    }
    let space = match teams::space(crate::vault_probe::client(), team).await {
        Ok(space) => space,
        Err(e) => {
            // No longer theirs: nothing more is read or written there.
            if e == teams::TeamsError::NoSuchTeam {
                if let Some(open) = OPEN.lock().unwrap().as_mut() {
                    open.remove(team);
                }
            }
            return Err(e.to_string());
        }
    };
    if let Some(open) = kept.filter(|open| open.generation == space.generation) {
        let open = Open { at: std::time::Instant::now(), ..open };
        OPEN.lock().unwrap().get_or_insert_with(Default::default).insert(team.to_string(), open.clone());
        return Ok(open);
    }
    let line = line()?;
    let (app_id, client) = crate::dna::open_team_07(line.admin_port, line.app_port, &line.lair, &line.resource_dir, line.agent.get_raw_39(), team, space.generation, &space.network_seed).await?;
    log::info!("[teams] {} is open (generation {})", app_id, space.generation);
    link_here(state, &client, &line.agent).await?;
    // The team moved: its earlier networks are switched off. The person
    // who was removed still knows their seed.
    let tag = flowsta_hc_lines::team::team_tag(team);
    for earlier in crate::dna::team_networks_07(line.admin_port).await.unwrap_or_default().iter().filter(|network| network.tag == tag && network.generation < space.generation && network.enabled) {
        match crate::dna::switch_team_off_07(line.admin_port, &earlier.app_id).await {
            Ok(()) => log::info!("[teams] {} is switched off: the team moved to generation {}", earlier.app_id, space.generation),
            Err(e) => log::warn!("[teams] {} was not switched off: {}", earlier.app_id, e),
        }
    }
    let open = Open { generation: space.generation, client, app: space.app.clone(), at: std::time::Instant::now() };
    OPEN.lock().unwrap().get_or_insert_with(Default::default).insert(team.to_string(), open.clone());
    Ok(open)
}

/// The identity link as the linking zome stores it.
#[derive(serde::Deserialize, Debug)]
struct SamePerson {
    agent_a: AgentPubKey,
    signature_a: Signature,
    agent_b: AgentPubKey,
    signature_b: Signature,
}

/// The person's identity link, written in a team's network when it is not
/// there yet. Links are per network, and the Vault's signature is over
/// the two keys alone, so the link made at sign-in is read from the public
/// network and written again here: nothing is asked of the person.
async fn link_here(state: &Arc<AppState>, team_client: &crate::hc::AppClient, me: &AgentPubKey) -> Result<(), String> {
    let link = load_identity_link(&state.data_dir).ok_or(ERR_NOT_LINKED)?;
    let identity = parse_agent_pub_key_string(&link.vault_agent_pub_key)?;
    if linked_agent_keys_with(team_client, me).await?.contains(&identity) {
        return Ok(());
    }
    let active = state.app_client.lock().await.clone().ok_or("Conductor not ready")?;
    let hash = crate::hc::action_hash(&link.entry_action_hash)?;
    let found = call_zome(&active, POLLS_ZOME, "get_poll", crate::hc::encode(&hash)?).await?;
    let record = crate::hc::record_opt(active.line(), &found)?.ok_or("Your identity link was not found on this device. Sign in with Flowsta again.")?;
    let same: SamePerson = decode_entry(&record)?;
    let signature = if same.agent_a == identity {
        same.signature_a
    } else if same.agent_b == identity {
        same.signature_b
    } else {
        return Err("Your identity link names another identity. Sign in with Flowsta again.".into());
    };

    #[derive(serde::Serialize, Debug)]
    struct Input {
        external_agent: AgentPubKey,
        external_signature: Vec<u8>,
    }
    let input = Input { external_agent: identity, external_signature: signature.0.to_vec() };
    call_zome(team_client, AGENT_LINKING_ZOME, "create_external_link", crate::hc::encode(&input)?).await?;
    log::info!("[teams] the identity link is written in the team's network");
    Ok(())
}

/// The identity each key is linked to in a team's network, as teams name
/// it. A key with no link there has none: what it wrote counts for nobody.
async fn identities_in(client: &crate::hc::AppClient, keys: &[String]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for key in keys {
        if out.contains_key(key) {
            continue;
        }
        let Ok(agent) = AgentPubKey::try_from(key.clone()) else { continue };
        match linked_agent_keys_with(client, &agent).await {
            Ok(linked) => {
                if let Some(identity) = linked.first() {
                    out.insert(key.clone(), did_of(&identity.to_string()));
                }
            }
            Err(e) => log::debug!("[teams] {}'s identity link did not come: {}", key, e),
        }
    }
    out
}

/// Ask the person's Vault about the identities behind `keys`, 200 at a time.
async fn checked(team: &str, identities: &HashMap<String, String>) -> Result<Vec<teams::Checked>, String> {
    let mut who: Vec<String> = identities.values().cloned().collect();
    who.sort();
    who.dedup();
    let mut out = Vec::new();
    for part in who.chunks(200) {
        out.push(teams::check(crate::vault_probe::client(), team, part).await.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// A poll of a team, as the page lists it.
#[derive(serde::Serialize)]
pub struct TeamPoll {
    pub hash: String,
    pub poll: Poll,
    /// The key that wrote it.
    pub author: String,
    /// The identity that key is linked to.
    pub author_identity: String,
}

/// What a team's network holds, with what did not count.
#[derive(serde::Serialize)]
pub struct TeamPolls {
    pub polls: Vec<TeamPoll>,
    /// Polls in the network whose author the Vault does not confirm: not
    /// in the team, or not given the power to create one.
    pub set_aside: u32,
}

/// The team's polls: those created by someone the team's agreement lets
/// create one, as the person's own Vault reads it.
#[tauri::command]
pub async fn team_polls(state: tauri::State<'_, Arc<AppState>>, team: String) -> Result<TeamPolls, String> {
    team_polls_in(state.inner(), &team).await
}

pub(crate) async fn team_polls_in(state: &Arc<AppState>, team: &str) -> Result<TeamPolls, String> {
    require_identity_link(state).await?;
    let open = open(state, team).await?;
    let found = read_or_local(&open.client, "get_all_polls", crate::hc::encode(&())?).await?;
    let records = crate::hc::records(open.client.line(), &found)?;
    let authors: Vec<String> = records.iter().map(|record| record.author.clone()).collect();
    let identities = identities_in(&open.client, &authors).await;
    let answers = checked(team, &identities).await?;
    let create = power(&open.app, CREATE);
    let mut out = TeamPolls { polls: Vec::new(), set_aside: 0 };
    for record in &records {
        let Ok(poll) = decode_entry::<Poll>(record) else { continue };
        match identities.get(&record.author).filter(|did| answers.iter().any(|answer| answer.can(did, &create))) {
            Some(did) => out.polls.push(TeamPoll { hash: record.action_hash.clone(), poll, author: record.author.clone(), author_identity: did.clone() }),
            None => out.set_aside += 1,
        }
    }
    if out.set_aside > 0 {
        log::info!("[teams] {} poll(s) in the team's network are not shown: the Vault does not confirm their author may create one", out.set_aside);
    }
    Ok(out)
}

/// Create a poll in a team.
#[tauri::command]
pub async fn team_create_poll(state: tauri::State<'_, Arc<AppState>>, team: String, title: String, description: String, options: Vec<String>, closes_at: Option<i64>) -> Result<String, String> {
    team_create_poll_in(state.inner(), &team, title, description, options, closes_at, true).await
}

/// `asked` is false only from the test harness: it writes without asking
/// the Vault first, as another program holding the seed could, to show
/// that the other members' copies of the app set the poll aside.
pub(crate) async fn team_create_poll_in(state: &Arc<AppState>, team: &str, title: String, description: String, options: Vec<String>, closes_at: Option<i64>, asked: bool) -> Result<String, String> {
    require_identity_link(state).await?;
    if asked {
        let mine = teams::teams(crate::vault_probe::client()).await.map_err(|e| e.to_string())?;
        if !mine.teams.iter().any(|one| one.team == team && one.can(&power(&mine.app, CREATE))) {
            return Err("Your role in this team does not create polls.".into());
        }
    }
    let open = open(state, team).await?;
    // Names are shown: everyone in a team knows who is in it.
    let input = CreatePollInput { title, description, options, closes_at, poll_type: Some("Public".to_string()) };
    let made = call_zome(&open.client, POLLS_ZOME, "create_poll", crate::hc::encode(&input)?).await?;
    let hash: ActionHash = crate::hc::decode(&made)?;
    Ok(hash.to_string())
}

/// Vote in a team's poll.
#[tauri::command]
pub async fn team_vote(state: tauri::State<'_, Arc<AppState>>, team: String, poll: String, option_index: u32) -> Result<String, String> {
    team_vote_in(state.inner(), &team, &poll, option_index, true).await
}

pub(crate) async fn team_vote_in(state: &Arc<AppState>, team: &str, poll: &str, option_index: u32, asked: bool) -> Result<String, String> {
    let link = require_identity_link(state).await?;
    let open = open(state, team).await?;
    if asked {
        let me = did_of(&link.vault_agent_pub_key);
        let answer = teams::check(crate::vault_probe::client(), team, std::slice::from_ref(&me)).await.map_err(|e| e.to_string())?;
        if !answer.is_person(&me) {
            return Err("Only a person in the team votes in its polls.".into());
        }
        if !answer.can(&me, &power(&open.app, VOTE)) {
            return Err("Your role in this team does not vote in its polls.".into());
        }
    }
    // A team's polls are public ones: a vote carries the name the person
    // goes by, as the profile this app keeps from their Vault has it.
    let profile = load_cached_profile(&state.data_dir);
    let display_name = profile.as_ref().and_then(|p| p.display_name.clone()).filter(|name| !name.trim().is_empty()).unwrap_or_else(|| "A team member".to_string());
    let profile_picture = profile.and_then(|p| p.profile_picture);
    let input = CastVoteInput { poll_action_hash: crate::hc::action_hash(poll)?, option_index, display_name: Some(display_name), profile_picture };
    let made = call_zome(&open.client, POLLS_ZOME, "cast_vote", crate::hc::encode(&input)?).await?;
    let hash: ActionHash = crate::hc::decode(&made)?;
    Ok(hash.to_string())
}

/// A vote that counts in a team's poll.
#[derive(serde::Serialize)]
pub struct TeamVote {
    pub hash: String,
    pub option_index: u32,
    pub voter: String,
    pub voter_identity: String,
}

#[derive(serde::Serialize)]
pub struct TeamVotes {
    pub votes: Vec<TeamVote>,
    /// Votes in the network that do not count: from someone not in the
    /// team, from an AI, from someone not given the power to vote, or a
    /// second vote of one person.
    pub set_aside: u32,
}

/// The votes that count in a team's poll: one for each person the team's
/// agreement lets vote, as the person's own Vault reads it.
#[tauri::command]
pub async fn team_votes(state: tauri::State<'_, Arc<AppState>>, team: String, poll: String) -> Result<TeamVotes, String> {
    team_votes_in(state.inner(), &team, &poll).await
}

pub(crate) async fn team_votes_in(state: &Arc<AppState>, team: &str, poll: &str) -> Result<TeamVotes, String> {
    require_identity_link(state).await?;
    let open = open(state, team).await?;
    let found = read_or_local(&open.client, "get_poll_votes", crate::hc::encode(&crate::hc::action_hash(poll)?)?).await?;
    let records = crate::hc::records(open.client.line(), &found)?;
    let voters: Vec<String> = records.iter().map(|record| record.author.clone()).collect();
    let identities = identities_in(&open.client, &voters).await;
    let answers = checked(team, &identities).await?;
    let vote = power(&open.app, VOTE);
    let mut out = TeamVotes { votes: Vec::new(), set_aside: 0 };
    let mut cast: Vec<(&crate::hc::RecordView, Vote)> = Vec::new();
    for record in &records {
        if let Ok(vote) = decode_entry::<Vote>(record) {
            cast.push((record, vote));
        }
    }
    let by: Vec<Option<&String>> = cast.iter().map(|(record, _)| identities.get(&record.author)).collect();
    for (((record, cast), did), counts) in cast.iter().zip(&by).zip(counting(&by, &answers, &vote)) {
        match did {
            Some(did) if counts => out.votes.push(TeamVote { hash: record.action_hash.clone(), option_index: cast.option_index, voter: record.author.clone(), voter_identity: (*did).clone() }),
            _ => out.set_aside += 1,
        }
    }
    Ok(out)
}

/// Which votes count, in the order cast: one for each person the team lets
/// vote, whichever of their keys cast it, and the first stands. A vote by
/// an AI, by someone not in the team or not given the power, or by a key
/// tied to no identity, does not.
fn counting(by: &[Option<&String>], answers: &[teams::Checked], vote: &str) -> Vec<bool> {
    let mut counted = std::collections::HashSet::<&String>::new();
    by.iter().map(|did| did.is_some_and(|did| answers.iter().any(|answer| answer.is_person(did) && answer.can(did, vote)) && counted.insert(did))).collect()
}

/// Test harness: every team network installed here, with whether it runs.
#[cfg_attr(not(feature = "harness"), allow(dead_code))]
pub(crate) async fn team_networks_seen() -> Result<Vec<serde_json::Value>, String> {
    let networks = crate::dna::team_networks_07(line()?.admin_port).await?;
    Ok(networks.iter().map(|network| serde_json::json!({ "app_id": network.app_id, "generation": network.generation, "enabled": network.enabled })).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vote_counts_once_for_each_person_the_team_lets_vote_and_never_for_an_ai() {
        let vote = power("proofpoll", VOTE);
        let member = |did: &str, kind: Option<teams::Kind>, can: &[&str]| teams::Member { did: did.into(), kind, can: can.iter().map(|part| power("proofpoll", part)).collect() };
        let checked = |paused: Vec<String>, ended: bool| teams::Checked {
            team: "t".into(),
            generation: 1,
            ended,
            paused,
            members: vec![member("sam", Some(teams::Kind::Person), &[VOTE]), member("ada", Some(teams::Kind::Person), &[CREATE]), member("bot", Some(teams::Kind::Ai), &[VOTE]), member("out", None, &[])],
        };
        let (sam, ada, bot, out) = ("sam".to_string(), "ada".to_string(), "bot".to_string(), "out".to_string());
        // Sam votes, an AI given the power votes, Sam votes again from another key,
        // someone without the power, someone outside the team, a key tied to nobody.
        let by = [Some(&sam), Some(&bot), Some(&sam), Some(&ada), Some(&out), None];
        assert_eq!(counting(&by, &[checked(Vec::new(), false)], &vote), [true, false, false, false, false, false]);
        assert_eq!(counting(&by, &[checked(vec!["app:proofpoll:polls".into()], false)], &vote), [false; 6], "a paused tool counts nothing new");
        assert_eq!(counting(&by, &[checked(Vec::new(), true)], &vote), [false; 6], "an ended team counts nothing");
    }

    #[test]
    fn a_team_is_listed_with_what_the_person_may_do_in_it() {
        let can = |part: &str| teams::Power { power: power("proofpoll", part), says: String::new(), how: "do".into() };
        let team = |title: &str, can: Vec<teams::Power>, ended: bool, paused: Vec<String>| teams::Team { team: format!("id-{title}"), title: title.into(), ended, roles: vec!["member".into()], can, paused };
        let mine = teams::Teams {
            app: "proofpoll".into(),
            teams: vec![
                team("Runs it", vec![can(CREATE), can(VOTE)], false, Vec::new()),
                team("Votes", vec![can(VOTE)], false, Vec::new()),
                team("Paused", vec![can(CREATE), can(VOTE)], false, vec!["app:proofpoll:polls".into()]),
                team("Ended", vec![can(CREATE), can(VOTE)], true, Vec::new()),
            ],
        };
        let listed: Vec<(String, bool, bool)> = items(&mine).into_iter().map(|item| (item.title, item.can_create, item.can_vote)).collect();
        assert_eq!(listed, [("Runs it".to_string(), true, true), ("Votes".to_string(), false, true), ("Paused".to_string(), false, false), ("Ended".to_string(), false, false)]);
        assert_eq!((power("proofpoll", CREATE), did_of("uhCAkSam")), ("app:proofpoll:polls:create".to_string(), "did:flowsta:uhCAkSam".to_string()));
    }
}
