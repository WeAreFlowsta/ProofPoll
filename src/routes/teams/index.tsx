import {
  component$,
  useSignal,
  useVisibleTask$,
  useContext,
  $,
} from "@builder.io/qwik";
import { linkedContext } from "~/lib/context";
import {
  teamList,
  teamPolls,
  teamCreatePoll,
  teamVote,
  teamVotes,
  tally,
  type TeamItem,
  type TeamPoll,
  type TeamVote,
} from "~/lib/holochain";

/** Teams are made in Flowsta Vault: this opens it on New team. */
const VAULT_TEAMS_LINK = "flowsta://teams/v1";

export default component$(() => {
  const linked = useContext(linkedContext);
  const teams = useSignal<TeamItem[]>([]);
  const loading = useSignal(true);
  const error = useSignal<string | null>(null);
  const openTeam = useSignal<string | null>(null);
  const polls = useSignal<TeamPoll[]>([]);
  const votes = useSignal<Record<string, TeamVote[]>>({});
  const loadingPolls = useSignal(false);
  const creating = useSignal(false);
  const title = useSignal("");
  const optionsText = useSignal("");
  const busy = useSignal(false);

  const say = $((e: unknown, fallback: string) => {
    error.value =
      (e as { message?: string })?.message ||
      (typeof e === "string" ? e : "") ||
      fallback;
  });

  const loadTeams = $(async () => {
    error.value = null;
    try {
      teams.value = await teamList();
    } catch (e) {
      await say(e, "Your teams could not be read");
    } finally {
      loading.value = false;
    }
  });

  const loadPolls = $(async (team: string) => {
    loadingPolls.value = true;
    error.value = null;
    try {
      const found = await teamPolls(team);
      const counted: Record<string, TeamVote[]> = {};
      for (const poll of found.polls) {
        counted[poll.hash] = (await teamVotes(team, poll.hash)).votes;
      }
      if (openTeam.value === team) {
        polls.value = found.polls;
        votes.value = counted;
      }
    } catch (e) {
      await say(e, "This team's polls could not be read");
    } finally {
      loadingPolls.value = false;
    }
  });

  // eslint-disable-next-line qwik/no-use-visible-task
  useVisibleTask$(async () => {
    if (!linked.value) {
      loading.value = false;
      return;
    }
    await loadTeams();
  });

  const choose = $(async (team: string) => {
    openTeam.value = team;
    polls.value = [];
    votes.value = {};
    creating.value = false;
    await loadPolls(team);
  });

  const create = $(async () => {
    const team = openTeam.value;
    const options = optionsText.value
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    if (!team || !title.value.trim() || options.length < 2) return;
    busy.value = true;
    error.value = null;
    try {
      await teamCreatePoll(team, title.value.trim(), "", options, null);
      title.value = "";
      optionsText.value = "";
      creating.value = false;
      await loadPolls(team);
    } catch (e) {
      await say(e, "The poll was not created");
    } finally {
      busy.value = false;
    }
  });

  const vote = $(async (poll: string, option: number) => {
    const team = openTeam.value;
    if (!team) return;
    busy.value = true;
    error.value = null;
    try {
      await teamVote(team, poll, option);
      await loadPolls(team);
    } catch (e) {
      await say(e, "Your vote was not cast");
    } finally {
      busy.value = false;
    }
  });

  const openVault = $(async () => {
    const { open } = await import("@tauri-apps/plugin-shell");
    await open(VAULT_TEAMS_LINK);
  });

  if (!linked.value) {
    return (
      <div class="max-w-xl mx-auto text-center py-16">
        <h1 class="text-2xl font-bold mb-4">Teams</h1>
        <p class="text-gray-400" data-testid="teams-signed-out">
          Sign in with Flowsta to see your teams' polls.
        </p>
      </div>
    );
  }

  if (loading.value) {
    return (
      <div
        class="flex flex-col items-center justify-center py-16 gap-4"
        data-testid="teams-loading"
      >
        <div class="w-8 h-8 border-2 border-indigo-500 border-t-transparent rounded-full animate-spin" />
        <p class="text-gray-400">Asking Flowsta Vault for your teams...</p>
      </div>
    );
  }

  const team = teams.value.find((one) => one.team === openTeam.value);

  return (
    <div class="max-w-2xl mx-auto">
      <div class="flex items-center justify-between mb-6">
        <h1 class="text-2xl font-bold">{team ? team.title : "Teams"}</h1>
        {team && (
          <button
            type="button"
            data-testid="teams-back"
            onClick$={() => (openTeam.value = null)}
            class="text-sm text-gray-400 hover:text-gray-200"
          >
            All teams
          </button>
        )}
      </div>

      {error.value && (
        <div
          class="bg-red-900/50 border border-red-700 text-red-300 px-4 py-3 rounded-lg mb-4 text-sm"
          data-testid="teams-error"
        >
          {error.value}
        </div>
      )}

      {!team &&
        (teams.value.length === 0 ? (
          <div
            class="bg-gray-900 border border-gray-800 rounded-lg p-8 text-center"
            data-testid="teams-empty"
          >
            <p class="text-gray-400 mb-4">
              Teams are made in Flowsta Vault. A team that adds ProofPoll gets
              polls only its members see.
            </p>
            <button
              type="button"
              data-testid="teams-open-vault"
              onClick$={openVault}
              class="bg-indigo-600 hover:bg-indigo-500 text-white font-medium px-4 py-1.5 rounded-full text-sm"
            >
              Open Flowsta Vault
            </button>
          </div>
        ) : (
          <div class="space-y-3" data-testid="teams-list">
            {teams.value.map((one) => (
              <button
                key={one.team}
                type="button"
                data-testid="teams-row"
                onClick$={() => choose(one.team)}
                class="w-full text-left bg-gray-900 border border-gray-800 hover:border-gray-700 rounded-lg p-5"
              >
                <div class="font-medium text-white">{one.title}</div>
                <div class="text-xs text-gray-500 mt-1">
                  {one.ended ? "This team has ended" : one.roles.join(", ")}
                </div>
              </button>
            ))}
          </div>
        ))}

      {team && (
        <div>
          {team.can_create && !creating.value && (
            <div class="flex justify-end mb-4">
              <button
                type="button"
                data-testid="teams-create-open"
                onClick$={() => (creating.value = true)}
                class="bg-indigo-600 hover:bg-indigo-500 text-white font-medium px-4 py-1.5 rounded-full text-sm"
              >
                New poll
              </button>
            </div>
          )}

          {creating.value && (
            <div
              class="bg-gray-900 border border-gray-800 rounded-lg p-5 mb-4"
              data-testid="teams-create"
            >
              <input
                type="text"
                data-testid="teams-create-title"
                placeholder="What is the question?"
                value={title.value}
                onInput$={(_, el) => (title.value = el.value)}
                class="w-full bg-gray-800 border border-gray-700 rounded-lg px-3 py-2 text-sm text-white mb-3"
              />
              <textarea
                data-testid="teams-create-options"
                placeholder="One option on each line"
                rows={4}
                value={optionsText.value}
                onInput$={(_, el) => (optionsText.value = el.value)}
                class="w-full bg-gray-800 border border-gray-700 rounded-lg px-3 py-2 text-sm text-white mb-3"
              />
              <div class="flex justify-end gap-2">
                <button
                  type="button"
                  onClick$={() => (creating.value = false)}
                  class="text-sm text-gray-400 hover:text-gray-200 px-3 py-1.5"
                >
                  Cancel
                </button>
                <button
                  type="button"
                  data-testid="teams-create-send"
                  disabled={busy.value}
                  onClick$={create}
                  class="bg-indigo-600 hover:bg-indigo-500 disabled:opacity-50 text-white font-medium px-4 py-1.5 rounded-full text-sm"
                >
                  {busy.value ? "Creating..." : "Create"}
                </button>
              </div>
            </div>
          )}

          {loadingPolls.value && polls.value.length === 0 ? (
            <p class="text-gray-400 text-sm" data-testid="teams-polls-loading">
              Opening the team's polls...
            </p>
          ) : polls.value.length === 0 ? (
            <div
              class="bg-gray-900 border border-gray-800 rounded-lg p-8 text-center"
              data-testid="teams-polls-empty"
            >
              <p class="text-gray-400">No polls in this team yet.</p>
            </div>
          ) : (
            <div class="space-y-3" data-testid="teams-polls">
              {polls.value.map((poll) => {
                const counted = votes.value[poll.hash] ?? [];
                const counts = tally(poll.poll.options, counted);
                return (
                  <div
                    key={poll.hash}
                    data-testid="teams-poll"
                    class="bg-gray-900 border border-gray-800 rounded-lg p-5"
                  >
                    <h3 class="font-medium text-white mb-3">
                      {poll.poll.title}
                    </h3>
                    <div class="space-y-2">
                      {poll.poll.options.map((option, index) => (
                        <div
                          key={index}
                          class="flex items-center justify-between gap-3"
                        >
                          <span class="text-sm text-gray-300">{option}</span>
                          <span class="flex items-center gap-3">
                            <span
                              class="text-xs text-gray-500"
                              data-testid="teams-poll-count"
                            >
                              {counts[index]}
                            </span>
                            {team.can_vote && (
                              <button
                                type="button"
                                data-testid="teams-poll-vote"
                                disabled={busy.value}
                                onClick$={() => vote(poll.hash, index)}
                                class="text-xs text-indigo-400 border border-indigo-500/50 hover:bg-indigo-500/20 px-2 py-1 rounded disabled:opacity-50"
                              >
                                Vote
                              </button>
                            )}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
});
