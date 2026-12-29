# The agent clip: from a working agent's card, Enter opens its ticket page
# and Enter on its session steps into the agent's own terminal, full screen;
# a line is typed to it the ordinary way, and ^] steps back to the page
# while it works on. Run through record.sh (`record.sh agent`), never
# alone: it builds the sandbox this tape expects in DEMO_* and MESIMON_*.
# The take in the README is the real claude (record.sh with a key file), so
# every wait on the agent is for the shape of its screen, never its words;
# each also matches the stand-in.

Output agent.gif

Set Shell "bash"
Set FontFamily "JetBrains Mono,JetBrainsMono Nerd Font Mono,Menlo,monospace"
Set FontSize 14
# 121 x 30 cells: a ticket page of 121 columns or more has the wider rail
# and the larger shin. The clips that stay on the board are 120 wide.
Set Width 1142
Set Height 590
Set Padding 12
Set Framerate 24
Set TypingSpeed 55ms
Set CursorBlink false
Set Theme { "name": "graphite", "background": "#131417", "foreground": "#E9E7E1", "cursor": "#F1EFE9", "selection": "#272B31", "black": "#131417", "red": "#D5809A", "green": "#6FBFB0", "yellow": "#F0A93A", "blue": "#46ACFC", "magenta": "#D182DA", "cyan": "#00BCB9", "white": "#E9E7E1", "brightBlack": "#5E5B55", "brightRed": "#F47A7A", "brightGreen": "#7EB850", "brightYellow": "#BAA601", "brightBlue": "#00B8D8", "brightMagenta": "#9697FF", "brightCyan": "#20C188", "brightWhite": "#F1EFE9" }

Hide
Type 'cd "$DEMO_REPO" && clear && exec python3 "$DEMO_TERM" "$DEMO_MESIMON"'
Enter
# The board is up once the agent seed.py started is spinning. The cursor
# goes to its card, in the next column, before the take opens.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Rate/
Type "l"
Sleep 0.5s
Show

# The board, one agent at work.
Sleep 1.8s

# Enter on the card is its ticket page, the cursor on the agent's session.
Enter
Wait+Screen@10s /SESSIONS/
Sleep 2s

# Enter on the session steps into the agent itself, full screen: claude at
# work, or the stand-in, which draws its pane the same way. The bottom row
# names where you are and the way back.
Enter
Wait+Screen@10s /Back to Mesimon/
Sleep 1.2s

# Typed the ordinary way. A busy claude queues it and takes it up at its
# next step, however long the step it is on runs, so the wait is cut: the
# take picks up at the agent's answer under the message.
Type "Also log each 429"
Sleep 0.4s
Enter
Sleep 1.5s
Hide
Wait+Screen@120s /(?s)Also log each 429.*⏺|with the client/
Show
Sleep 2.5s

# ^] steps back to the ticket page, the agent still at work.
Ctrl+]
Wait+Screen@5s /SESSIONS/
Sleep 2.8s
