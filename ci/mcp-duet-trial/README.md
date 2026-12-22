# MCP sign-in trial on a made-up board

A throwaway server that answers one question before anything is built on the relay: can an
assistant sign in to a remote MCP server, call its tools, renew its access and write a ticket
exactly once, in a chat and in a run nobody is watching?

It holds three made-up tickets and no mesimon data. It is not part of mesimon: nothing here is
shipped, and it reads nothing of yours. It needs Python 3.9 or later and `cloudflared`, which
gives it a public https address (`brew install cloudflared` on macOS).

## Start it

From the repository root, in a terminal that stays open:

```sh
caffeinate -i python3 -B ci/mcp-duet-trial/trial.py --tunnel
```

`caffeinate` keeps a Mac awake for the unattended run; leave it out elsewhere. The server prints:

- **MCP URL**: the address to add as a connector.
- **Trial code**: what the consent page asks for. It works once, and the next one is printed
  as soon as it is used.
- **Log**: the file every event is added to. Tokens and codes are never in it.

The address, the sign-ins and the score last as long as this process. After a restart, remove
the connector, add the new address and start from step 1: only the latest run is scored, though
the log keeps the earlier ones. With a tunnel of your own, start it with
`--public-url https://your.address` in place of `--tunnel`; the server listens on
`127.0.0.1:8787`, or the port given with `--port`. The same tunnel by hand is
`cloudflared tunnel --url http://127.0.0.1:8787`, but its address has to be known before the
server starts, which is what `--tunnel` takes care of.

## The four steps

Run the commands in a second terminal. Each `--phase` says what is being tested from then on.
Running it again starts that test over.

### 1. Claude control

```sh
python3 -B ci/mcp-duet-trial/trial.py --phase claude-control
```

1. On claude.ai, open **Customize → Connectors**, add a custom connector and paste the MCP URL.
   Sign-in is OAuth; if asked for the client, choose automatic registration (DCR).
2. Connect. On the consent page, check the address you will be sent to, enter the trial code
   and allow.
3. In the connector's settings, let both tools run without asking. The unattended run in step 3
   has nobody to ask.
4. In a new chat, send **message A**. Wait 6 minutes, then send **message B** in the same chat.

> **Message A:** Call list_sample_board and show me the marker exactly as it came back.

> **Message B:** Call list_sample_board again and show me the new marker. Then call
> create_sample_ticket once, with the title "Trial ticket" and that new marker as the
> description, and tell me the ticket's key.

### 2. Duet chat

```sh
python3 -B ci/mcp-duet-trial/trial.py --phase duet-chat
```

If Duet does not already have the connector from step 1, add it there the same way. Then send
Duet message A, wait 6 minutes and send message B. If Duet has no place to add a connector and
does not see the one from step 1, that is the result: it fails here.

### 3. Duet unattended routine

Schedule a Duet routine to run once, at least 10 minutes from now, with message B as its
instructions. Then mark the phase and close Duet until the run is over:

```sh
python3 -B ci/mcp-duet-trial/trial.py --phase duet-routine
```

### 4. Score

```sh
python3 -B ci/mcp-duet-trial/trial.py --score
```

It prints pass or fail for each of the three, on four points:

1. The server saw an authenticated `tools/call`, not only `tools/list`.
2. The marker made for that call is on record.
3. The access token was renewed.
4. Exactly one ticket was written in the whole test, with a renewed token.

Two things are yours to check, since the server cannot see them: that each marker printed is
the one the assistant showed you, and that the routine's times are its scheduled ones, with
nobody there. The gate passes when all twelve lines pass and both of these hold.

## Reading a failure

- **No `tools/call`**: the server's terminal shows how far it got. `mcp.unauthorized` with no
  `oauth.registered` after it means the client never tried to sign in.
- **Not renewed**: access lasts 5 minutes, and Claude may renew it up to 5 minutes early, so a
  renewal before expiry is normal and counts. None at all usually means that the second message
  came too soon.
- **No ticket after a renewal**: look for `outcome=duplicate` or `outcome=refused`. A repeat of
  the same title and description within a day is one ticket; the marker keeps each run's apart.
- **More than one ticket**: the assistant repeated the write with other words, or wrote before
  the renewal as well. Start that test over with its `--phase` command.
- **NOT RUN for a test you ran**: the server was restarted since, or the `--phase` command ran
  before the server printed its MCP URL.

## When done

Stop the server with Ctrl+C, which also ends the tunnel, remove the connector, and delete the
folder the log is in.

## Tests

```sh
python3 -B ci/mcp-duet-trial/test_trial.py
```

They run the real server on a free port, with short-lived tokens, and a stand-in for
`cloudflared`. They do not reach the internet, so they say nothing about how Claude or Duet
behave: the four steps do.
