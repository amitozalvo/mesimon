# The needs-you clip: an ordinary ticket's agent raises two hands, its card
# lights on the board, Enter opens its page, and both are answered under
# NEEDS YOU: a decision by picking a choice, a question by typing. Run
# through record.sh (`record.sh needs-you`), never alone: seed.py has
# started the ticket's agent, which starts its work as the take opens
# (stub-claude.py, `needs`).

Output needs-you.gif

Set Shell "bash"
Set FontFamily "JetBrains Mono,JetBrainsMono Nerd Font Mono,Menlo,monospace"
Set FontSize 14
# 121 x 34 cells. A ticket page of 121 columns or more has the wider rail
# and the larger shin, and the shin stands under the rail's last row: with
# NEEDS YOU on the rail, 30 rows leave the larger one no room and the page
# draws the small one. The clips that stay on the board are 120 x 30.
Set Width 1142
Set Height 647
Set Padding 12
Set Framerate 24
Set TypingSpeed 55ms
Set CursorBlink false
Set Theme { "name": "graphite", "background": "#131417", "foreground": "#E9E7E1", "cursor": "#F1EFE9", "selection": "#272B31", "black": "#131417", "red": "#D5809A", "green": "#6FBFB0", "yellow": "#F0A93A", "blue": "#46ACFC", "magenta": "#D182DA", "cyan": "#00BCB9", "white": "#E9E7E1", "brightBlack": "#5E5B55", "brightRed": "#F47A7A", "brightGreen": "#7EB850", "brightYellow": "#BAA601", "brightBlue": "#00B8D8", "brightMagenta": "#9697FF", "brightCyan": "#20C188", "brightWhite": "#F1EFE9" }

Hide
Type 'cd "$DEMO_REPO" && clear && exec python3 "$DEMO_TERM" "$DEMO_MESIMON"'
Enter
# The board is up once both agents are spinning. The cursor goes to the
# ticket's card, in the next column, before the take opens.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Export/
Type "l"
Sleep 0.5s
Show

# The board: two agents at work.
Sleep 1.5s

# The agent raises two hands and ends its turn: the card lights, in REVIEW,
# and the cursor goes with it.
Wait+Screen@30s /REVIEW +2/
Sleep 2.2s

# Enter on the lit card is its page: both hands under NEEDS YOU.
Enter
Sleep 2s

# Up from the session to the nearest hand, the decision. Enter lists its
# choices, and Enter sends the recommended one.
Type "k"
Sleep 1.4s
Enter
Sleep 1.6s
Enter
Wait+Screen@20s /answered/
Sleep 1.4s

# One more up, the question: Enter opens a line for the answer, and Enter
# sends what was typed.
Type "k"
Sleep 1.2s
Enter
Sleep 0.9s
Type "links.csv"
Sleep 0.7s
Enter
Sleep 1.6s

# Back down to the session: the agent has both answers and works on.
Type "j"
Sleep 0.3s
Type "j"
Wait+Screen@20s /finishing the export/
Sleep 3s
