# Projects

A project is a person's own grouping of workspaces, channels and links (`specs/agent-data-flow-v1.md`,
"Projects"). The part of it that can be shared between the person's devices is kept on their home
server, so every device shows the same projects. This page is the server's contract for it: what is
stored, what the server checks, how two devices' edits meet, and who can read it. What the app does
with a project is the client's.

## What is stored

Per account, any number of projects up to the limits below, each:

```json
{
  "id": "0193a5b0-6c1e-7a00-8000-000000000001",
  "name": "Spring launch",
  "places": {
    "0193a5b0-0000-7000-8000-00000000000a": { "all": false, "channelIds": ["0193a5b0-…"] },
    "0193a5b0-0000-7000-8000-00000000000b": { "all": true, "channelIds": [] }
  },
  "links": [ { "label": "Board", "url": "https://example.com/board" } ]
}
```

- **`id`**: a UUID the client made when the person created the project.
- **`name`**: what the person called it.
- **`places`**: the workspaces the project holds, keyed by workspace id. `all: true` holds the whole
  workspace, every channel the person can see in it; otherwise `channelIds` lists the channels it
  holds there.
- **`links`**: links the person keeps with the project, each a `label` and a `url`.

With each project the server keeps `editedAt`, when the person made the edit, as their client said
(below), whether the project was deleted, and when the server stored it.

Only this part travels. A project's folder, its agent program and model, whether its agents may
read, its handoff notes, its last brief and its agent identities stay on each device, sealed with
the account vault, and reach no server.

Nothing is stored until the person saves a project.

## What the server checks

`saveProject` refuses with `VALIDATION`, naming what failed, a project whose:

- `id` is not a UUID;
- `name` is not 1 to 80 characters after trimming spaces at both ends, or holds a control
  character;
- `places` is not a JSON object of at most 50 workspaces keyed by workspace id (a UUID), each an
  object of exactly `all` (true or false) and `channelIds` (a list of at most 200 channel ids, UUIDs,
  none twice, and none when `all` is true);
- `links` holds more than 20 links, or a link whose `label` is not 1 to 80 characters after trimming
  or holds a control character, or whose `url` is not an absolute `http` or `https` URL with a host,
  of at most 2048 characters;
- whole, written as compact JSON, `{ id, name, places, links }`, takes more than 64 KiB (65,536
  bytes).

A field the server doesn't know, in the project or in a place, is refused too: a client sends only
what this page names.

The server stores the name and labels trimmed and the ids as lowercase UUIDs. It doesn't check that
a workspace or channel exists or that the person can see it: a project may hold a workspace on
another server, or a channel the person has since left, and the app says so.

**The limits.** A person keeps at most 100 projects that are not deleted. A save that would make a
project live, one not stored yet or one stored as deleted, is refused with `VALIDATION` ("A person
keeps at most 100 projects") when 100 are live; deleting one frees a place at once.

Deleted projects count too, against a wider limit: a person keeps at most 1000 rows, deleted ones
included until they are purged (below). A save or deletion that would add a row, of a project not
stored yet, is refused with `VALIDATION` ("A person keeps at most 1000 projects, deleted ones
counted for 90 days") when 1000 are stored. A deletion of a project not stored still stores it as
deleted, so an older save arriving later doesn't bring it back; only this limit refuses it.

Changing a live project, or deleting a stored one, is never refused.

## Newest edit wins

Each save and deletion carries `editedAt`, the time the person made the change on their device. A
device that was offline sends its change later with the time it was made. Each project is settled
on its own.

`saveProject(project, editedAt)` and `deleteProject(id, editedAt)`:

1. check the project as above;
2. take `editedAt`, or the server's own clock when `editedAt` is later than it;
3. when the stored project's `editedAt` is later than that, keep the stored project, deleted or
   not, and answer `stored: false` with it;
4. otherwise refuse with `VALIDATION` when the change would pass a limit (above);
5. otherwise store the change with that `editedAt` and answer `stored: true` with it.

The comparison and the write are one step, and a person's saves are taken one at a time, so of two
changes arriving together the one with the later `editedAt` is kept. A client that gets `stored:
false` shows the project it was given. A client that fetches a project newer than its own copy does
the same.

## Deletion

`deleteProject` keeps the project's row with no name, places or links and `deleted` true, so an older
edit from a device that was offline can't bring the project back. A save made later than the
deletion does bring it back. `projects` lists deleted projects too, so every device removes them.

The rows of deleted projects are kept 90 days after the server stored the deletion, then the hourly
purge removes them (`operations/background-jobs.md`). After that the id is unknown again, and a save
of it is stored whatever its `editedAt`.

## Who can read it

Only its owner, signed in at their home server. No other person, workspace Owner or Moderator reads
or changes another person's projects through the API, and two people's projects never meet, even
under the same id. The server's operator can read them in the database, as every other setting.

A person from another server signed in here, whose home server is elsewhere, gets `FORBIDDEN` from
`projects`, `saveProject` and `deleteProject`: their projects live at their own server. A bot has
none.

Saving and deleting are ordinary mutations: they need the CSRF header and count against the
per-session mutation limit (`api.md`, "Limits"). They write no audit entry, since a project is the
person's own, as their Home layout is. The server's logs never contain a project's name, places or
links.

**What it holds.** The names of the person's projects, the ids of the workspaces and channels each
holds, and the links. No message, file or note. A project holding a workspace on another server
stores that workspace's and its channels' ids at the person's home server; that server learns which
channels the person groups together, and the workspace's own host learns nothing from it.

**Account deletion.** The projects stay while the deletion waits out its grace period. When the
purge runs they are removed, deleted ones included, with the account's other settings (`api.md`,
"Deleting an account").

## Encrypted channels

A project names an encrypted channel by its ids only. Nothing of the channel's messages goes into a
project.

## Across servers

Projects live on the person's home server only. What a project shows of each workspace comes from
that workspace's own host, the way the app reaches it anyway, and a host never sees the project.
When the home server can't be reached, the app shows its copy of the projects.

## What a client keeps

A client keeps, per account on each device, a copy of the projects it last fetched and the changes
not yet sent, each with its `editedAt`, which it sends once the server answers. It keeps the parts
that never travel (above) beside them.

The web app shows projects and everything but their agent parts: sessions, Wrap up, Brief me, the
folder and the agent program need the desktop app.

## Older servers

A server that doesn't list `projects` in `serverInfo.capabilities` keeps no projects, and a client
doesn't call `projects`, `saveProject` or `deleteProject` there. After a rollback to such a server the stored projects stay in
the database and come back with the next upgrade (`operations/upgrade.md`).
