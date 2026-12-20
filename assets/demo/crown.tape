# The crown clip, on the board: a ticket that waits in TODO with its brief
# is crowned with ^o and started with Shift+Enter, and its agent runs the
# board: it starts an agent on each of two tickets, a bolt to each card, and
# raises its hand for the person, so its own card lights. The crown's ticket
# is on the shared checkout (seed.py, `IN_CHECKOUT`); its workers get
# worktrees. crown-page.tape is the same board a moment later, on the
# crown's ticket page. Run through record.sh, never alone:
#
#   assets/demo/record.sh crown
#
# stub-claude.py is the crowned agent; every edit is its call through the
# real `mesimon mcp` shim, and each card it touches lights on its own.
#
# Alt+Enter below is Shift+Enter: kitty-term.py delivers it as the kitty
# report a real terminal sends (see that file for why).

Output crown.gif

Set Shell "bash"
Set FontFamily "JetBrains Mono,JetBrainsMono Nerd Font Mono,Menlo,monospace"
Set FontSize 14
# 120 x 30 cells, the width the board's goldens are drawn at.
Set Width 1132
Set Height 590
Set Padding 12
Set Framerate 24
Set TypingSpeed 55ms
Set CursorBlink false
Set Theme { "name": "graphite", "background": "#131417", "foreground": "#E9E7E1", "cursor": "#F1EFE9", "selection": "#272B31", "black": "#131417", "red": "#D5809A", "green": "#6FBFB0", "yellow": "#F0A93A", "blue": "#46ACFC", "magenta": "#D182DA", "cyan": "#00BCB9", "white": "#E9E7E1", "brightBlack": "#5E5B55", "brightRed": "#F47A7A", "brightGreen": "#7EB850", "brightYellow": "#BAA601", "brightBlue": "#00B8D8", "brightMagenta": "#9697FF", "brightCyan": "#20C188", "brightWhite": "#F1EFE9" }

Hide
Type 'cd "$DEMO_REPO" && clear && exec python3 "$DEMO_TERM" "$DEMO_MESIMON"'
Enter
# The board is up once the crown's ticket is drawn, in the CROWN column
# stacked under TODO. The cursor goes down TODO's four cards and CROWN's
# heading to it before the take opens.
Wait+Screen@20s /Release 1\.0/
Type@120ms "jjjjj"
Sleep 0.5s
Show

# The board: four tickets in TODO, nothing started, and one in CROWN.
Sleep 2s

# ^o crowns the ticket before its agent starts.
Ctrl+O
Sleep 1.8s

# Shift+Enter starts its agent; a blank Enter sends the title and brief.
Alt+Enter
Sleep 1.2s
Enter

# The crowned agent runs the board from its own column, which it never
# leaves: an agent on each of two tickets, whose cards go to IN PROGRESS
# and spin, and one question for the person, which lights its own card.
Wait+Screen@30s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Health/
Wait+Screen@30s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Release notes/
Wait+Screen@30s /Tag 1\.0 once/
Sleep 4.5s
