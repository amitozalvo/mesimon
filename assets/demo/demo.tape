# The README's first clip: start an agent from a card, answer the hand it
# raises on its ticket's page, and merge its branch. The card moves by the
# columns' own rules: to IN PROGRESS when its agent starts, to REVIEW when
# its turn ends. Run through record.sh, never alone: it builds the sandbox
# this tape expects in DEMO_* and MESIMON_*.
#
# Alt+Enter below is Shift+Enter: kitty-term.py delivers it as the kitty
# report a real terminal sends (see that file for why).

Output ../demo.gif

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
# The board is up once the agent seed.py started is spinning.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Rate/
Show

# The board, one agent already at work.
Sleep 2s

# Shift+Enter on the first ticket: start an agent and ask it. A blank
# Enter sends the ticket's own title and description.
Alt+Enter
Sleep 1.2s
Enter

# It works: the card moves to IN PROGRESS and spins. Then its agent raises
# its hand and ends its turn: the card lights, in REVIEW.
Wait+Screen@30s /Include expired links/
Sleep 2s

# Enter on the lit card is its page. Up to the hand under NEEDS YOU: Enter
# lists its choices, and Enter sends the recommended one.
Enter
Sleep 1.5s
Type "k"
Sleep 1s
Enter
Sleep 1.5s
Enter
Wait+Screen@20s /answered/
Sleep 1.2s

# Back on the board the agent is at work again, then done: its card ticks.
Escape
Wait+Screen@30s /✓ Stats as JSON/
Sleep 1.5s

# `m` opens the merge dialog and `m` merges: the branch is fast-forwarded
# into main and the card moves to DONE.
Type "m"
Sleep 1.5s
Type "m"
Wait+Screen@15s /DONE +2/
Sleep 1.5s
# The dialog offers to tell the agent it landed; Esc leaves the board.
Escape
Sleep 3s
