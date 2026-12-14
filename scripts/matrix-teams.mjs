/**
 * A team's polls between two people, each with their own Flowsta Vault and
 * their own ProofPoll (scripts/matrix-teams.sh starts all four).
 *
 * A starts a team with B in the Vault and adds this app to it: those who
 * run the team create polls, everyone votes. Then, in ProofPoll: A creates
 * a poll and B reads it and votes; B, who may not create one, is refused,
 * and a poll B writes anyway is set aside by A's copy of the app, because
 * A's Vault does not confirm it; A removes B, the team's space moves, and
 * B's copy of the app is given nothing more.
 *
 * `--setup` registers a staging test app that says what it lets people do
 * in a team, prints its client id and stops.
 */

import crypto from 'node:crypto';
import { record, until, op, waitReady, sleep, summary } from './matrix-lib.mjs';

const VA = process.env.VAULT_A;
const VB = process.env.VAULT_B;
const PA = process.env.PP_A;
const PB = process.env.PP_B;
const ORIGIN = process.env.ORIGIN || 'https://ourtest.flowsta.com';
const CLIENT_ID = process.env.CLIENT_ID || '';
const API = process.env.API_URL || 'https://auth-api-staging.flowsta.com';
const SETUP = process.argv.includes('--setup');
const short = (v) => JSON.stringify(v ?? null).slice(0, 260);

async function vault(base, path, { method = 'GET', body } = {}) {
  const r = await fetch(`${base}${path}`, {
    method,
    headers: { 'content-type': 'application/json', origin: ORIGIN },
    body: body === undefined ? undefined : JSON.stringify(body),
  }).catch(() => null);
  return { status: r?.status ?? 0, data: r ? await r.json().catch(() => null) : null };
}
/** One of the Vault's team actions, as its Teams page makes them. */
async function ag(base, body) {
  const r = await vault(base, '/dev/agreement', { method: 'POST', body });
  return { ok: r.status === 200, data: r.data?.data, why: r.data?.description || '' };
}
/** Wait for something, with both Vaults fetching what was sent to them. */
async function both(test, secs = 120) {
  const t0 = Date.now();
  for (;;) {
    await ag(VA, { do: 'round' });
    await ag(VB, { do: 'round' });
    const got = await test().catch(() => null);
    const waited = Math.round((Date.now() - t0) / 1000);
    if (got) return { ok: true, secs: waited, got };
    if (waited > secs) return { ok: false, secs: waited, got };
    await sleep(3000);
  }
}
async function identity(base, tag) {
  const made = await vault(base, '/dev/setup-identity', {
    method: 'POST',
    body: {
      api_url: API,
      password: `Matrix-teams-${crypto.randomBytes(6).toString('hex')}!`,
      email: `pp-teams-${tag}-${Date.now()}@example.com`,
      display_name: `ProofPoll Teams ${tag.toUpperCase()}`,
    },
  });
  record(`${tag.toUpperCase()}: an identity is created on staging`, made.status === 200 && !!made.data?.agent_pub_key, `${made.status} ${made.data?.error || ''}`);
  if (made.status !== 200) return null;
  const ready = await until(async () => (await vault(base, '/dev/status')).data?.conductor?.status === 'ready', 240);
  record(`${tag.toUpperCase()}: the Vault's conductor is ready`, ready);
  return made.data;
}

/** Register a staging app that says what it lets people do in a team. */
async function setup(A) {
  const dev = async (path, method, token, body) => {
    const r = await fetch(`${API}${path}`, {
      method,
      headers: { 'content-type': 'application/json', ...(token ? { authorization: `Bearer ${token}` } : {}) },
      body: body ? JSON.stringify(body) : undefined,
    }).catch(() => null);
    return { status: r?.status ?? 0, data: r ? await r.json().catch(() => ({})) : {} };
  };
  const ch = await dev('/auth/vault/challenge', 'POST', null, { client_id: 'flowsta' });
  const signed = await vault(VA, '/authenticate', {
    method: 'POST',
    body: { app_name: 'Flowsta', challenge: Buffer.from(ch.data?.challenge || '').toString('base64'), reason: 'Register the team polls test app' },
  });
  const tok = await dev('/auth/vault/token', 'POST', null, { challenge: ch.data?.challenge, agent_pub_key: A.agent_pub_key, signature: signed.data?.signature });
  const made = await dev('/developer/apps', 'POST', tok.data?.token, { name: 'ProofPoll (team test)', app_type: 'holochain' });
  const app = `pp-test-${crypto.randomBytes(4).toString('hex')}`;
  const put = await dev(`/developer/apps/${made.data?.id}`, 'PUT', tok.data?.token, {
    teamPowers: {
      format: 'flowsta.app-team-powers.v1',
      app,
      powers: [
        { power: `app:${app}:polls:create`, says: 'Create a poll', suggest: 'run' },
        { power: `app:${app}:polls:vote`, says: 'Vote in a poll', suggest: 'everyone' },
      ],
      tools: { polls: 'Polls' },
    },
  });
  record('a staging app is registered and says what it lets people do in a team', made.status === 201 && put.status === 200, `app ${made.status}, declared ${put.status} ${short(put.data)}`);
  console.log(`\nclient id: ${made.data?.clientId}\nits id in teams: ${app}`);
}

async function run() {
  const A = await identity(VA, 'a');
  const B = await identity(VB, 'b');
  if (!A || !B) return;
  if (SETUP) return setup(A);

  console.log('\n── Each ProofPoll signs in through its own Vault');
  for (const [pp, who, me] of [[PA, 'A', A], [PB, 'B', B]]) {
    record(`${who}: ProofPoll is ready`, await waitReady(pp, 300));
    let linked = await op(pp, { op: 'link', client_id: CLIENT_ID });
    for (let again = 0; again < 2 && !linked.ok && /timed out/i.test(linked.error || ''); again++) {
      await sleep(30000);
      linked = await op(pp, { op: 'link', client_id: CLIENT_ID });
    }
    record(`${who}: ProofPoll links to the identity in its Vault`, linked.ok && linked.data?.vault_agent_pub_key === me.agent_pub_key, linked.error || linked.data?.vault_agent_pub_key);
  }

  console.log('\n── A team, made in the Vault, adds the app');
  const started = await ag(VA, {
    do: 'team-new',
    title: 'Poll Co',
    people: [B.did],
    setup: { kind: 'owner', remove: 'any_owner', added: 'team_keeps_and_copy', successor: null, after_days: 30, pause: 'owners' },
  });
  const team = started.data?.key;
  record('A starts a team it owns, with B', started.ok && !!team, `${started.why} ${short(started.data)}`);
  if (!team) return;
  const rowOf = async (base) => ((await ag(base, { do: 'list' })).data || []).find((row) => row.key === team);
  const arrived = await both(() => rowOf(VB));
  const joined = arrived.ok ? await ag(VB, { do: 'act', key: team, act: 'sign' }) : { ok: false, why: 'never arrived' };
  record('B signs it: the team exists', joined.ok && joined.data?.state === 'in_force', `${arrived.secs} s ${joined.why}`);
  const teamOn = async (base) => ((await ag(base, { do: 'teams' })).data || []).find((t) => t.team === team);
  const homeA = await both(async () => { const t = await teamOn(VA); return t?.home && t.founding_in_home && t.handed_to?.includes(B.did) ? t : null; }, 240);
  const homeB = await both(async () => { const t = await teamOn(VB); return t?.home && t.founding_in_home && t.in_team ? t : null; }, 600);
  record("both Vaults are in the team's home", homeA.ok && homeB.ok, `${homeA.secs} s ${homeB.secs} s`);
  if (!homeA.ok || !homeB.ok) return;
  const offered = await ag(VA, { do: 'team-apps', team });
  const offer = (offered.data?.apps || []).find((one) => one.added === false);
  record("A's Vault offers ProofPoll for the team, as the app suggests: those who run it create, everyone votes", offered.ok && offer?.setup?.powers?.length === 2, `${offered.why} ${short(offered.data)}`);
  if (!offer) return;
  const appId = offer.setup.app;
  const added = await ag(VA, { do: 'team-app-add', team, app: offer.setup });
  record("A adds the app: the team's agreement now says who can do what in it", added.ok && added.data?.placed === true, `${added.why} ${short(added.data)}`);

  console.log('\n── Each ProofPoll reads the team from its own Vault');
  const listed = async (pp) => ((await op(pp, { op: 'teams' })).data || []).find((one) => one.team === team);
  const seenA = await both(() => listed(PA), 180);
  record('A, who runs the team, may create polls and vote', seenA.ok && seenA.got.can_create === true && seenA.got.can_vote === true && seenA.got.title === 'Poll Co', `${seenA.secs} s ${short(seenA.got)}`);
  const seenB = await both(() => listed(PB), 600);
  record('B, a member, may vote and may not create polls', seenB.ok && seenB.got.can_create === false && seenB.got.can_vote === true, `${seenB.secs} s ${short(seenB.got)}`);
  if (!seenA.ok || !seenB.ok) return;

  console.log("\n── A poll in the team's own network");
  const created = await op(PA, { op: 'team_create_poll', team, title: 'Where do we meet?', description: '', options: ['Lisbon', 'Oslo'] }, 400);
  const poll = created.data;
  record("A creates a poll in the team's network", created.ok && typeof poll === 'string', created.error || poll);
  if (!created.ok) return;
  const networksA = await op(PA, { op: 'team_networks' });
  record("A's ProofPoll runs one network for the team, on the first generation of its space", networksA.ok && networksA.data?.length === 1 && networksA.data[0].generation === 1 && networksA.data[0].enabled === true, short(networksA.data));
  const pollsOn = async (pp) => (await op(pp, { op: 'team_polls', team }, 400)).data;
  const readB = await both(async () => { const got = await pollsOn(PB); return got?.polls?.some((one) => one.hash === poll) ? got : null; }, 900);
  const asB = readB.got?.polls?.find((one) => one.hash === poll);
  record("B's ProofPoll joins the same network and reads the poll, written by A's identity", readB.ok && asB?.author_identity === A.did && asB?.poll?.title === 'Where do we meet?', `${readB.secs} s ${short(readB.got)}`);

  console.log('\n── What the agreement does not allow');
  const refused = await op(PB, { op: 'team_create_poll', team, title: 'Not mine to ask', description: '', options: ['Yes', 'No'] });
  record('B asks to create a poll: ProofPoll refuses, from what the Vault says B may do', !refused.ok && /does not create polls/.test(refused.error || ''), refused.error || short(refused.data));
  const forced = await op(PB, { op: 'team_create_poll', team, title: 'Written anyway', description: '', options: ['Yes', 'No'], unasked: true }, 400);
  record("B's poll is written to the network anyway, as any holder of the seed could", forced.ok && typeof forced.data === 'string', forced.error || forced.data);
  const aside = await both(async () => { const got = await pollsOn(PA); return got?.set_aside >= 1 ? got : null; }, 900);
  record("A's ProofPoll holds that poll and does not show it: A's Vault does not confirm B may create one", aside.ok && aside.got.polls.length === 1 && aside.got.polls[0].hash === poll, `${aside.secs} s ${short(aside.got)}`);
  const ownB = await pollsOn(PB);
  record("B's own ProofPoll does not show it either: B's Vault says the same", ownB?.polls?.length === 1 && ownB.set_aside >= 1, short(ownB));

  console.log('\n── Votes');
  const votedB = await op(PB, { op: 'team_vote', team, poll, option: 1 }, 400);
  record('B votes', votedB.ok, votedB.error || votedB.data);
  const votedA = await op(PA, { op: 'team_vote', team, poll, option: 0 }, 400);
  record('A votes', votedA.ok, votedA.error || votedA.data);
  const votesOn = async (pp) => (await op(pp, { op: 'team_votes', team, poll }, 400)).data;
  const countA = await both(async () => { const got = await votesOn(PA); return got?.votes?.length === 2 ? got : null; }, 900);
  record("A's ProofPoll counts both votes, each for the identity that cast it", countA.ok && countA.got.votes.some((v) => v.voter_identity === A.did && v.option_index === 0) && countA.got.votes.some((v) => v.voter_identity === B.did && v.option_index === 1), `${countA.secs} s ${short(countA.got)}`);
  const countB = await both(async () => { const got = await votesOn(PB); return got?.votes?.length === 2 ? got : null; }, 900);
  record("B's ProofPoll counts the same two", countB.ok, `${countB.secs} s ${short(countB.got)}`);

  console.log('\n── A removes B');
  const removal = await ag(VA, { do: 'team-change', team, change: { act: 'remove', member: B.did }, note: 'The run removes B' });
  record('A removes B from the team', removal.ok && removal.data?.placed === true, `${removal.why} ${short(removal.data)}`);
  const moved = await both(async () => { const t = await teamOn(VA); return t?.generation === 2 && t.home ? t : null; }, 300);
  record("the team moves to a new home in A's Vault", moved.ok, `${moved.secs} s`);
  const goneB = await both(async () => ((await op(PB, { op: 'teams' })).ok && !(await listed(PB)) ? true : null), 900);
  record("B's ProofPoll is told of the team no more", goneB.ok, `${goneB.secs} s`);
  const closedB = await op(PB, { op: 'team_polls', team });
  record("B's ProofPoll reads nothing more of the team", !closedB.ok, closedB.error || short(closedB.data));
  const networksB = await op(PB, { op: 'team_networks' });
  record("B's ProofPoll has switched the team's network off", networksB.ok && networksB.data?.length === 1 && networksB.data[0].enabled === false, short(networksB.data));
  const movedA = await both(async () => { await pollsOn(PA); const got = (await op(PA, { op: 'team_networks' })).data || []; return got.some((n) => n.generation === 2 && n.enabled) && got.some((n) => n.generation === 1 && !n.enabled) ? got : null; }, 600);
  record("A's ProofPoll opens the team's new network and switches the earlier one off", movedA.ok, `${movedA.secs} s ${short(movedA.got)}`);
  const after = await op(PA, { op: 'team_create_poll', team, title: 'After the change', description: '', options: ['Yes', 'No'] }, 400);
  const afterA = await pollsOn(PA);
  record('A creates a poll in the new network, which B was never given', after.ok && afterA?.polls?.some((one) => one.hash === after.data), after.error || short(afterA));
  console.log(`\n(the app's id in teams this run: ${appId})`);
}

try {
  await run();
} catch (e) {
  record('the run reached its end', false, e.stack || String(e));
}
const { checks, failures } = summary();
console.log(`\nRESULT: ${checks - failures}/${checks} checks passed — ${failures ? `${failures} FAILED` : 'ALL GREEN'}`);
process.exit(failures ? 1 : 0);
