# The cost clip: `$` turns every card's corner from its age to what its
# agents cost this month, and `$` on a ticket's page charts that ticket by
# the hour, then by the day and the week. Run through record.sh
# (`record.sh cost`), never alone: it writes the board's cost ledger
# (seed.py, `costs`) with the daemon down, hours counted back from the take,
# and starts the daemon again over it.

Output cost.gif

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
# goes to its card, the costliest, in the next column, before the take opens.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Rate/
Type "l"
Sleep 0.5s
Show

# The board, each worked card with its age in the corner.
Sleep 1.8s

# `$`: the corners are costs, and the top row says for what period.
Type "$"
Wait+Screen@5s /costs this month/
Sleep 2.8s

# Enter is the card's page; `$` there charts the ticket, today by the hour.
Enter
Sleep 1.4s
Type "$"
Wait+Screen@5s /COST/
Sleep 2.6s

# Tab steps the period: days of the month, then weeks.
Tab
Sleep 2.4s
Tab
Sleep 2.6s

Escape
Sleep 0.8s
Escape
Sleep 2s
