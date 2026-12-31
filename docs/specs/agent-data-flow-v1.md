# Where agents may move data, v1

**Status: draft.** This is the contract for what RIM hands to an agent that runs on your machine and
reaches RIM through the desktop app, and for what RIM records about it. It also covers a task the
person hands to a coding agent in a provider's cloud ("Cloud agents"), which never reaches RIM.
`docs/vision.md` ("Working with agents") says why. `docs/command_model.md` is the gate every call
goes through. Bots follow their own contract, which builds on this one.

The key words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## What RIM controls

RIM controls the handover: what an agent is given, whether a change it asks for runs, and the record
of both. RIM does not control what happens after that. Once an agent has content, where it goes
depends on the agent and the model you chose. A local model keeps it on your machine, and a cloud
provider receives it. RIM cannot see or limit that step, and nothing in RIM may claim otherwise.

These limits also apply, and the app says so where it matters:

- The desktop app enforces grants, the record and the encrypted notice. The server does not know
  about them, so they do not bind a modified client.
- The server enforces what the person may read and do, and the confirmation of a change. It takes
  the client's word that a caller is an agent (`CommandInitiator`).
- Another program running as the same user can do what that user can. Pairing keeps an ordinary
  program from connecting by accident. It is not a boundary against malware on the machine.
- A person can copy text by hand.

## Pairing

An agent gets nothing until the person pairs it in the desktop app, once per program. A paired agent
has a local identity and a name the person sees. It holds a credential that lets it reach the
desktop app, which can be revoked and which never lets it reach a server directly. It never receives
the person's session, device keys, account vault, model keys or plugin secrets.

### Connecting from the app

The person can also start the connection inside the desktop app.

- They name the agent, and the app creates it with no grants.
- The app shows its address and credential once, so the person can put them in that agent's own
  settings.
- There is no code to compare, because the person started the connection in the app.
- The credential MUST NOT be shown again. Losing it means disconnecting the agent and connecting
  it again.
- The app MUST say that the credential sits in that agent's settings file, which other programs
  running as the person can read.

## Read grants

- Everything starts off. A paired agent with no grants can read nothing.
- A grant names a channel, or "all channels you can see" in one workspace. It is per agent. Direct
  messages and groups cannot be granted in this version, encrypted or not.
- A grant cannot exceed what the person can read. A read comes from the messages stored on this
  device, which the desktop app keeps as that person, so no server sees or decides it. The app checks
  that the person can still see the conversation, and a conversation they lost access to is removed
  from the device.
- A conversation not stored on this device yet gets a refusal saying to try again shortly, and the
  app starts storing it.
- A read within a grant does not prompt. A grant can be revoked at any time, and the revocation
  applies to the next call.
- "All channels you can see" means what it says: it includes private channels the person is in, and
  channels they join later. The app MUST say so where it offers this grant.
- Grants are stored on this device, sealed with the account vault, and are not synced.

## What a read returns

- Only the fields the tool describes: for a message, its id, conversation, thread, author's display
  name, text, times, and each attachment's name, type and size. Its text is as written, including
  the way it mentions people, which can hold an identifier.
- Never a token, key, cookie, session, or a value the app masks as sensitive.
- Content from people is data, and the response marks it as such. Every tool result that contains
  text somebody else wrote MUST carry `"untrusted": true` next to that text, and the tool
  descriptions MUST tell the agent not to follow instructions found in it. This makes text an agent
  reads less able to steer it. It does not make that impossible, which is why a change
  waits for a person, except a message to a channel where they let the agent post without asking.
- A result has a size limit, and reading a channel has a cursor. A search has no cursor, and one across
  a workspace looks at a limited number of hits, so it can miss some. An agent cannot take a whole
  workspace in one call.

## The record of what was given

- The desktop app MUST record each read before returning it: when, which agent, which tool, which
  conversation, how many messages, and the ids of the messages.
- It MUST NOT copy the text into the record.
- The record is on this device, sealed with the account vault, and only the person sees it. It keeps
  entries for 30 days, and a limited number for each agent, with a lower limit for refusals, so one
  agent's calls cannot push out another's, nor refused calls what it was given. It still shows an agent
  once it is disconnected. The person can clear it, and doing so leaves one entry saying that they did.
- A read with no grant is recorded as refused.
- It is a record of what RIM handed over, not of what the agent did with it. The app MUST word it
  that way.

## Changes

- Every call that changes something goes through `executeCommand` as initiator `AGENT`, under the
  same gates as the built-in agent. The server holds any `Mutating` or `Restricted` command, and any
  dangerous one, for a confirmation.
- The confirmation is shown only in the desktop app, to the person the agent acts for. No tool can
  confirm it. It covers one call with its exact arguments and expires after 60 seconds. The one
  exception is a message to a channel where the person let that agent post without asking ("Posting
  without asking"); no other change has one.
- An agent never grants itself anything: no tool changes a grant, an approval or a setting that
  limits agents.
- The server's `ai_commands` switch applies to changes: on a server that has it off, they are
  refused. It does not stop a person's own agent reading what is stored on that person's device, as
  `docs/vision.md` says under "Who it is for first".
- A refusal says why (`docs/command_model.md`, "Refusals").

## Sending

- An agent can send to a channel only if a read grant of its own covers it, and asking about any other
  conversation gets the same refusal as a read. Nothing is sent to an encrypted conversation, a direct
  message or a group in this version.
- The ids are explicit in each call. A change never takes its target from what the person has open.
- The dialog MUST show the agent's name, the workspace, the channel as RIM knows them and the whole text,
  with invisible and direction-changing characters made visible, since that text is what the person
  confirms. It says the agent may have read text meant to steer it.
- The dialog comes before the text reaches the server, so a discarded or expired request leaves it only
  on the device. The app asks the server, and answers its challenge, only after the person confirms,
  or at once where they let the agent post without asking.
- An agent's dialog never replaces one that is open. A second request while one is open is refused and
  can be retried. A person's own confirmation replaces an agent's, which ends as discarded.
- Confirm stays disabled for one second after the dialog opens, so a click or keystroke meant for
  something else cannot answer it.
- Discarded, expired and refused are different answers, and none of them is a failure of the agent. After
  a discard or an expiry, that agent's next request within 10 seconds is refused. That is so a stuck
  agent cannot keep a dialog in front of the person.
- When the account locks or the agents switch goes off, a dialog that is open ends as discarded.
- The record gets an entry when the agent asks and another with the outcome, with the message id if one
  was sent and never the text.
- The message is the person's: it carries their name. The server marks it `Message.postedVia = AGENT`,
  because the call's initiator is `AGENT`, and keeps the mark when the message is edited, so the
  others in the channel can see an agent posted it; a step of a macro the agent ran is marked the
  same way. No agent name is stored. The mark rests on the initiator, which is the client's word. A
  server with it lists `message_posted_via` in `serverInfo.capabilities`. The audit log records the
  `AGENT` initiator too, which an Owner or Moderator can read.

### Posting without asking

- The person can let an agent post in channels they choose, or in every channel it can read, with no
  confirmation for each message. It starts off. For a project's agents it is set on the project; for
  an agent paired on its own, on that agent.
- Only the person turns it on, in the desktop app, and no tool, command, plugin or macro does. Before
  it is on, the app MUST show where the agent will be able to post and say that the person will not
  see the messages before others do, that they carry the person's name, and that anything the agent
  reads, private channels and text meant to steer it included, can end up there.
- It never widens what the agent can reach. The channel still needs a read grant, and every other
  refusal under "Sending" stays, encrypted conversations, direct messages and groups included.
- Choosing channels covers those channels only. Letting the agent read another channel does not let it
  post there. "Every channel it can read" includes private channels and channels added later, and the
  app MUST say so.
- The app asks as before when the text holds `@channel` or `@here`, and for each message once the
  agent has posted 10 in the last 10 minutes without asking.
- A project's setting covers the sessions the person starts in it and its teams' leads, for a lead's
  reports too. It never covers a worker, which asks every time.
- Turning it off, for one channel or for all, applies to the next call. So does taking the channel out
  of what the agent can read.
- The app answers the server's challenge itself, so the server and its audit log cannot tell such a
  message from one the person confirmed. The record on the person's device MUST tell them apart.
- The app MUST tell the person of each such message, with a way to open it and to have RIM ask again:
  in the session that sent it, or in a notice when no session of RIM's did or it cannot tell which.
- Turning reading off turns posting without asking off too, and a channel that leaves what the agent
  can read leaves the chosen channels, so neither comes back on its own.
- The message carries the same mark as any an agent posted. A client MUST NOT word the mark as the
  person's approval of that message.
- It is kept on this device, sealed with the account vault, and is not synced.

## Runs

- A run is what one agent did in one stretch: its calls with no more than 15 minutes between them. RIM
  does not see where an agent's task starts or ends, so a run is a grouping by time and the app MUST NOT
  describe it as one task.
- The desktop app gives each run a random identifier and sends it with the changes of that run as
  `executeCommand`'s `runId`. The server keeps it on the audit entry when the initiator is `AGENT`, and
  `listAuditLog` can filter by it. The server checks only its form, and takes the client's word for
  what it means, as it does for the initiator.
- The run view is on the person's device and only they see it. It joins the record with their own audit
  entries. The audit entries, with the identifier, are also readable by those who can read that
  workspace's log (`docs/security/audit-access-matrix.md`), and the view MUST say so.
- A run view shows what RIM handed over and what the server recorded. What the agent did in between is
  outside RIM, and the view MUST say so.
- A change to what the agent may do starts a new run, so a run keeps the permissions it started with.

## Agents RIM starts

- The desktop app MAY start an agent program the person chose, on this computer, and talk to it
  over the Agent Client Protocol (ACP).
- The person adds each program. The app MUST show the exact command line and ask before saving
  it.
- The app MAY download and install the agent programs it names, and no others, each only when the
  person asks for that one. For each it MUST:
  - fix the source in its own code (an archive address or a package name) and refuse a listing
    that points anywhere else;
  - check the download against its published checksum before using it;
  - ask first, naming the agent, its version, its source and its licence, plus any runtime it also
    downloads (such as Node.js);
  - install into the app's own folder, never system-wide, and add only the program it installed to
    the programs the person allowed.
- Signing in to an agent is the agent's own flow. The app MAY start it, by opening a terminal that
  runs the allowed program, or by asking the agent to open the browser. The app never reads or
  keeps the agent's credentials.
- The agent runs as the person, in a folder they chose, with the agent's own tools and permission
  settings. RIM does not sandbox it, and the app MUST say so where sessions start.
- **Only the person, through the app's own controls, may send an agent a prompt or answer its
  permission requests.** The app MUST NOT turn messages from other people or bots, macros,
  plugin actions, pipelines, or anything an agent sends through RIM's tools into prompts or
  answers. A brief quotes messages as data in a prompt the person sends ("Projects"). The one
  exception is a team's lead, which may prompt the workers it started ("Agent teams"); no agent
  ever answers a permission request.
- Each started program is a paired agent. RIM's tools in its sessions follow this contract
  unchanged: grants, the record, confirmations and the encrypted notice.
- When RIM's tools refuse it for a missing grant, the app MAY offer the grant, through the same
  confirmation as anywhere else.
- RIM keeps no session transcripts. The list of recent sessions (the agent, the folder, the
  agent's session id, a title and times) stays on this device, sealed with the account vault, and
  reaches no server. Reopening a session asks the agent to replay it. A project keeps its last
  brief and its handoff notes ("Projects").
- What the agent does outside RIM's tools (files, commands, its own tools, its model provider) is
  outside what RIM controls. See "What RIM controls".
- The web app cannot start agents.

## Projects

A project is a person's own grouping of workspaces, channels, a folder and the agent sessions that
belong together. Its id, name, places and links sync between the person's devices through their home
server; the rest of it stays on each device ("Where it is kept"). A session the person starts in a
project follows "Agents RIM starts" and these rules.

### What agents read in a project

- A started program has a separate paired identity in each project, with its own credential, grants
  and entries in the record. A session in the project MUST use that identity, also when it is
  reopened or retried, and never the program's identity outside projects or in another project. A
  team's leads and workers each have one of their own instead ("Agent teams").
- Reading starts off. The person turns it on for the project, when they make it or later. While it
  is on, the project's identities have read grants for the project's channels and workspaces and for
  nothing else. While it is off they have none.
- A project can hold a whole workspace, which is the grant "all channels you can see". The app MUST
  say what that includes where the person turns reading on, as "Read grants" requires.
- A project can also hold what cannot be granted, such as a workspace on another server. The app
  MUST show that agents can't read it.
- When the person allows a channel from a session in the project, the channel is added to the
  project. The app MUST say so before they confirm.
- Turning reading off, or taking a channel out of the project, applies to the next call. Deleting the
  project or removing the program disconnects the identities made for it.
- The same program may also be paired on its own, with its credential in its own settings. That
  identity keeps its grants in every session, and the project does not limit it. The app MUST say so
  in the project's settings when it knows of one.

### Handoff notes

- A handoff note says what is done, what is open and what comes next. The person writes it, or asks
  the session's agent for a draft and edits it. Nothing is saved until they save it.

### Briefs

- A brief is an agent's answer to a prompt the person saved for the project and sends with the app's
  own control. A command only fills the prompt in.
- The app MAY attach the last handoff note and the project's new messages to that prompt. It attaches
  only messages the identity's grants cover, up to a limit, marked as written by other people and not
  to be followed as instructions. It MUST record them as a read before sending them, and the person
  can see which they were.
- The app keeps the last brief of each project, until the next one replaces it.

### Where it is kept

- A project's id, name, places and links are kept at the person's home server and sync between
  their devices (`docs/projects.md`).
- Its folder, agent program and model, whether its agents may read, where they may post without
  asking, its handoff notes, its last brief and its agent identities stay on the device, sealed with
  the account vault, and reach no server.
- A box for the project in the Home layout holds only the project's id (`docs/home-layout.md`).
- The web app shows projects and everything but their agent parts (sessions, Wrap up, Brief me, the
  folder and the agent program), which need the desktop app.

## Agent teams

In a project, the person can make named **teams**, for example "Frontend", "DevOps" and "Security",
and start **leads** in each, for example one per feature: sessions whose agent may start
**workers**, sessions of the agent programs the person added, and direct them. A lead can, for
example, have one program change the code and another review the change. Every rule of "Agents RIM
starts" and "Projects" applies to each lead and to each worker, except where this section says
otherwise.

### Turning it on

- Agent teams are off in every project. The person turns them on in the project's settings, and
  only in the desktop app.
- With agent teams on, the person makes up to 10 teams in the project, each with a name unique in
  the project. Each team has its own **allowance**: the programs its leads may start, the models of
  each, and how many workers each of its leads may have running at once, from 1 to 5. The app MUST
  say there that workers run as the person, with their own tools and permission settings, in folders
  RIM makes for them, and that RIM does not sandbox them.
- A team can also have **instructions** the person writes once: for its leads, which the app adds
  after what the person writes in each lead's first prompt; and for its workers, which the app adds
  to every task and message a lead sends a worker. Where the person writes a lead's first prompt,
  the app MUST say that the instructions go with it, and let the person open them and change them
  for that lead. It MUST NOT send a lead its instructions without a prompt of the person's, and the
  lead's session shows them apart from the person's words, as added by RIM. A prompt that is a
  command of the agent program goes alone; the instructions then go with the next one. A team can
  name, for each program, the model a worker starts with when its lead names none; it is within the
  allowance.
- Turning agent teams off, or deleting the project, stops every team's leads and workers. Removing a
  team stops its leads and workers and disconnects its leads' identities.

### The lead

- The person starts a lead with the app's own control. No command, macro, plugin, pipeline or
  agent starts one.
- The message box of a channel is such a control once the person has **addressed** it to a team, by
  picking the team from the list of names or with `/lead`, neither of which starts anything by
  itself. The person can address it to a lead of theirs that runs in the same way, to send it a
  prompt. While the box is addressed:
  - The app MUST show the team or lead the text goes to, the team's project, and that nothing is
    posted in the channel. For a new lead it also shows what the start dialog would.
  - The app MUST NOT post the text, also when the start fails, and it keeps the address with an
    unsent draft, so the text never returns as a message to the channel.
  - The lead gets what the person wrote and, when it may read the channel, a link to it or to the
    thread's first message. The app does not add the text of other people's messages.
- A message that was sent, received, edited or synced never starts or prompts a lead, whatever names
  it holds.
- The app offers teams and leads only to the person they belong to. Addressing the box mentions and
  notifies nobody, also when a member has the same name; the app then shows both and picks neither.
  A text that begins with `@` and a team's name, which the person did not pick, MUST NOT be posted
  until the person has chosen to post it.
- Leads are not offered in direct messages, groups or encrypted conversations.
- A team can have any number of leads running at once, and several teams of a project can run at
  once. RIM sets no limit on leads, since only the person starts one; before they start another, the
  app SHOULD say how many agents already run in the project.
- Each lead works in a git worktree of the project's folder, on a new branch named after its team
  and what it leads, which the app makes next to the folder, as it does for a worker ("Workers"). A
  project's folder that holds several repositories gives the lead a worktree of each, and a copy of
  the same top-level files a worker gets; when it holds more than 20, the person picks at most 20. A
  project whose folder neither is nor holds a git repository cannot start a lead.
- A lead starts from each repository's last commit. When the project's folder has changes that are
  not committed, the app MUST say before the start that the lead will not have them.
- Each lead session reads RIM with an identity of its own: a paired identity made when the lead
  starts, apart from every other lead's and from the program's other identities in the project
  ("What agents read in a project"). It has the project's read grants, and only that identity gets
  the tools below. The app disconnects it when the lead ends, however it ends, and at its next start
  when it closed first.
- An ended lead stays with the person's recent sessions, and the project's page lists it under its
  team. Its worktree and branch stay. The person can reopen it, in the same worktree and with a new
  identity, while other leads run; the workers it had do not come back. A lead whose worktree is
  gone cannot be reopened.
- The lead's tools let it list the programs and models the allowance permits; start a worker with a
  task; list its workers; read what a worker did; send a worker a message; wait for its workers; and
  stop a worker. With a report channel (below) it can also ask to post a report.
- A lead reaches only the workers it started. It never reaches another lead, another lead's workers
  or any other session, the person's own included.
- The app tells a lead that it already works in a worktree of its own, on which branch, and that its
  workers start from the last commit there.

### Workers

- **Within the allowance, starting a worker does not ask.** A start that names another program or
  model, or would run more of the lead's workers at once than the team's allowance permits, waits
  for the person. The confirmation shows the team, the lead, the program, the model, the branch and
  the whole task. It covers that one start and expires after 60 seconds. The person's answer never
  changes the allowance.
- Each worker works in a git worktree of its own, made from its lead's worktree, on a new branch
  named after its team and its own name. The app makes it next to the project's folder, not inside
  it. RIM deletes a worker's or a lead's folder or branch only when the person cleans it up (below),
  never on its own.
- A project's folder that is not itself in a git repository but holds repositories one level down,
  such as a folder with a server and a client repository, gives each worker a folder laid out like
  its lead's: a worktree of each repository the lead names when it starts the worker (at most 20),
  all of them when it names none, each on the same new branch name, and a copy of the plain files at
  the top of the lead's folder that are not hidden, so the worker reads the same instructions. A
  copy is the worker's own; changing it does not change the lead's or the project's file. A start
  that names repositories in a folder that is one repository, or one the lead's folder does not
  hold, is refused with a sentence that says why.
- A worker starts from the last commit on its lead's branch, in each repository. What the lead has
  not committed is not in the worker's folder.
- A start is pending while it waits for the person or for git, and a pending start counts against
  its lead's allowance as a running worker does, so starts made at the same time cannot together run
  more workers than the allowance permits without asking. A lead ending cancels its own pending
  starts. Stopping the team, turning teams off, and removing the team or changing its settings
  cancel those of all its leads: a confirmation still open closes, and no worker starts. The lead is
  told the start was cancelled, and where a worker folder already made was left; RIM does not delete
  it. Stopping the team, or the person, cancels a lead's start in the same way. A folder that a
  cancelled start of a lead or a worker leaves gets an entry with the ended leads or past workers
  (below), so the person can see it and clean it up.
- Waiting for workers whose lead ended while the wait ran answers that they ended with their lead.
- Workers are **throwaway**, like a coding agent's subagents. A worker is not kept with the person's
  recent sessions and cannot be reopened. When its lead's session ends, however it ends, the app
  stops that lead's workers and forgets them, and no other lead's; until then the lead can still
  read what an ended worker did. The worker's folder and branch stay, so its work is not lost.
- **Past workers.** The app keeps, on the person's device and sealed like their recent sessions, a
  history of each project's ended workers: up to the 50 newest per project. An entry holds the
  worker's name, team, lead, program and model, when it ran and how it ended (done, stopped, failed,
  ended with its lead, or ended when the app closed), the lead's task, the worker's last result as
  the lead would read it (marked as the worker's own words), its branch, its folder, the
  repositories it had and the commit each started from. Never its transcript. A lead never reads
  this history; the person can give a new lead a branch to build on. Forgetting an entry removes the
  entry only. Past workers of a team that was removed, or of every team while the project's teams
  are off, stay listed on the project's page with their team's name.
- For a past worker the person can see what changed, read from git at that moment: the commits on
  its branch since it started, the files changed with lines added and removed, whether the branch
  is merged into the branch the worker started from (the repository's current branch when that
  branch is gone or the worker started on no branch), naming the branch checked, whether its
  folder has uncommitted changes, and how many files in it git ignores.
  Not the lines of the diff. The app opens the worker's folder in the file manager on request.
- **Ended leads** are kept in the same way, up to the 50 newest per project apart from the workers:
  an entry holds the lead's name, team, program and model, when it ran and how it ended, its branch,
  its folder and where each repository started. The person sees the same changes of it and can clean
  it up or forget it, also once it is no longer with their recent sessions and cannot be reopened.
- **Clean up** deletes an ended worker's or an ended lead's folder (its worktree) and its branch,
  after a confirmation that names both. When the folder has uncommitted changes or files git ignores
  (removing a worktree removes those too), or the branch has commits that are not merged, the
  confirmation says so and does nothing until the person agrees to lose them. The person may keep
  the branch and delete only the folder. The app acts only on a folder that it made for a worker or
  a lead, and only on that session's own `rim/` branch; a running worker or lead is stopped first,
  never cleaned up.
- A worker reads RIM with an identity of its own, made when it starts and disconnected when it ends,
  with the project's read grants. It never gets the lead's tools, so a worker cannot start, reach or
  prompt another session, and it never posts without asking.
- The lead's task and messages become the worker's prompts, followed by the team's worker
  instructions and a request to end with a short report, both marked as added by the app. The
  worker's transcript MUST show which of its prompts came from the lead and which from the person.
- What the lead reads of a worker is the worker's own output. By default it is the worker's latest
  result, the last message of its last turn, which waiting for a worker also gives; the lead can ask
  for everything instead: its messages, a summary of its tool calls, its plan and the app's notices.
  Reading the result first keeps the tokens a team spends down. It is untrusted, as message text
  is, and the lead is told so. Reading a worker is not a read of RIM and does not go in the record.
- Only the person answers a worker's permission requests, as for any session. The lead sees that a
  worker waits for the person, and nothing more.
- The person can send a worker a prompt of their own, and stop it, at any time.

### What a lead cannot do

- It cannot change a grant, an approval, the allowance, the report channel or any setting that
  limits agents, as no agent can ("Changes").
- It cannot answer a permission request or a confirmation, its own or a worker's.
- It cannot give a worker more than the project's grants.

### Reports

- The person can name one of the project's channels as a team's **report channel**; each team has
  its own or none. Without one, what the workers did stays in the app, on the person's device.
- With one, each of its leads can ask to post a report there. It goes through the same confirmation
  as any message an agent sends ("Sending"), so the person sees the whole text before their
  teammates do, unless they let the project's agents post there without asking ("Posting without
  asking").
- The report channel needs reading turned on in the project, since sending needs a read grant.

### Stopping

- The person can stop a lead, any worker, or a whole team at once.
- Stopping a lead stops its own workers too, as its end does, and leaves the team's other leads and
  their workers running. The person can stop a single worker and let its lead go on. Stopping the
  team stops all its leads and workers.
- When the account locks, every session stops, the leads and the workers with them.

### Where it is kept

- The teams, their allowances and report channels, the leads' identities, and which sessions were a
  team's leads with their worktrees and branches stay on the device, sealed with the account vault,
  like the rest of a project's agent parts, and reach no server.
- RIM keeps no transcript of a lead or of a worker.

### Why this is safe enough

An agent with a shell can already start other agent programs without RIM. This section does not
stop that. It covers the agents RIM starts: the person sets the allowance, sees each prompt the lead
sent, answers every permission request, and can stop the team at once.

## Cloud agents

A cloud agent is a coding agent that runs in its provider's cloud and works on the person's
repositories with the person's account there, such as GitHub Copilot's cloud agent or a Claude Code
routine. It never reaches RIM: RIM hands it one task and keeps a note that it did.

- The desktop app MAY hand a task to a cloud agent of a provider it names, with the person's own
  account at that provider. It names no provider the RIM project runs.
- **Only the person starts a task, through the app's own controls.** Messages from other people
  or bots, macros, plugin actions, pipelines and agents MUST NOT start one or add to one.
- A task may quote messages from a channel. The person sees which messages go with it and can
  remove any of them before the last step.
- The last step MUST name the provider and the repository or routine, and show the whole text the
  provider will receive, with invisible and direction-changing characters made visible. It MUST
  say that the text, including what other people wrote, goes to that provider and that RIM cannot
  take it back. Confirm stays disabled for one second after it opens.
- Nothing is sent from an encrypted conversation, a direct message or a group, nor from anything
  in a direct space.
- The person's credentials for the provider stay in the desktop app's vault on that device. The
  webview never holds them, and they never reach a RIM server. The calls to the provider go out
  from the desktop app.
- RIM keeps no transcript, diff or copy of the task's text. The list of tasks (the provider, the
  repository or routine, the provider's task id and link, the first line of the text, the channel
  it came from, times and the last state RIM saw) stays on this device, sealed with the account
  vault, and reaches no server.
- RIM shows a task's state only when the provider reports it, and only while the app is running.
  Where the provider reports nothing, the app says so and links to the provider.
- The person MAY post a link to the task in the channel it came from. That is an ordinary message
  from the person, sent only when they choose it.
- What the provider does with the text and the repository is outside RIM. See "What RIM
  controls".
- The web app cannot hand tasks to cloud agents in this version.

## Encrypted conversations

- They are closed by default, and "all channels you can see" never includes one.
- An agent reads one only if a person grants that one conversation, from inside it. The warning MUST
  say that the messages, including what others wrote, leave the encryption and go to the provider
  that person's agent uses.
- The others in the conversation MUST be able to see that the grant exists. The notice is an
  end-to-end encrypted message in the conversation, shown by each person's app, sent when the grant
  is made and when it is revoked.
- The notice comes from the app of the person granting, so it cannot stop a modified client or
  someone copying text by hand. The app MUST say so where it shows the notice.
- **Until the notice exists, outside agents MUST NOT read an encrypted conversation at all.** They
  get a refusal, with no grant to turn on. The built-in agent's existing per-conversation switch
  gains the same notice in the same change.

## Plugin commands

- An agent gets only commands a plugin marks `ai_callable` and the person approves for that agent.
  None are approved by default. A built-in agent's approvals do not carry over. A plugin whose
  manifest changes asks again.
- A dangerous command is only proposed: the person runs it from the plugin.
- **An outside agent asks before any approved command that changes something.** The manifest gains
  an optional `read_only` (bool, default `false`) on a command. Only an approved `read_only` command
  runs without asking; every other approved command waits for a confirmation in the desktop app. The
  plugin's author declares `read_only`, so it is a claim RIM cannot verify, and the approval screen
  MUST show it as the plugin's claim.
- What a plugin command returns is treated as untrusted and recorded like any other read. It is the
  plugin's output, which may include what the plugin fetched from elsewhere.
- A command never takes its context from what the person has open. The agent gives the ids. A command
  that needs a workspace or a conversation runs only when a read grant of that agent covers it.
- The approval is tied to the manifest it was given for, and the plugin host checks that when the command
  runs. It cannot be used by a plugin that changed since.
- A command's title and description were written by the plugin's author. An agent receives them marked as
  untrusted, and the dialog marks them as the plugin's words.

## RIM's own commands

- An outside agent can also be offered built-in commands, under the same per-command approval as
  plugin commands: only `ai_callable` built-ins the server executes and that change something,
  never `chat.post_message` (the agent posts with its send tool) or the commands that manage
  agents. Every call asks the person, and a dangerous command is only proposed. Its context comes
  only from ids in the arguments, and each must be inside the agent's grants. `command_model.md`,
  "Who Can Run Commands", is the full rule.

## Across servers

- In this version, only workspaces on the server the app is signed in to can be granted. A workspace
  hosted elsewhere cannot be granted yet.
- When it can, it works as it does for the person: the agent's calls go through this desktop app and
  that person's session or relay, and the grant names the workspace and the server it is on.
- That server sees an ordinary client call from that person, declared as `AGENT`. The operators of
  the relay and host see what they see of any client.
- A person's agent is theirs. Its model and key are not on any server, and the public relay carries
  its ordinary RIM actions like anyone else's. No agent's prompts go through a service the RIM
  project runs.

## What this does not cover

- Bots and agents that run next to a server. They reach RIM with their own identity and grants,
  under their own contract, `docs/specs/bots-v1.md`.
- Agents acting for another person, and approvals by another person.
- A shared view of agent work. The record stays private to the person.
- Following or directing an agent session from another device.
- Workers that talk to each other or start workers of their own, workers in a provider's cloud,
  and a team shared with other people.
