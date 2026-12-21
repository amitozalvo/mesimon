# The hands-on clip: the crown clip's board with no crown on it, run by the
# person. They start an agent on each of two tickets, answer the hand one
# raises on its ticket's page, and merge the other's branch while the first
# is back at work. Run through record.sh (`record.sh hands-on`), never
# alone: the stand-in's `health` and `ordered` are the two agents.

Output hands-on.gif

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
# The board is up once its first ticket is drawn.
Wait+Screen@20s /Health check/
Show

# The board: four tickets in TODO, nothing started.
Sleep 1.5s

# Shift+Enter on the first ticket starts its agent; a blank Enter sends
# the title and brief. The card moves to IN PROGRESS and spins.
Alt+Enter
Sleep 1.2s
Enter
Wait+Screen@20s /IN PROGRESS +1/
Sleep 1.2s

# Back to TODO, and the same on the next ticket: two agents at work.
Type "h"
Sleep 0.8s
Alt+Enter
Sleep 1s
Enter

# The second raises its hand and its card lights; the first is done.
Wait+Screen@30s /breaking changes first/
Sleep 1.5s

# Enter on the lit card is its page. Up to the hand under NEEDS YOU: Enter
# lists its choices, and Enter sends the recommended one.
Enter
Sleep 1.3s
Type "k"
Sleep 0.9s
Enter
Sleep 1.3s
Enter
Wait+Screen@20s /answered/
Sleep 1s

# Back on the board that agent is at work again. One column right is the
# finished ticket: `m` opens the merge dialog and `m` merges it to DONE.
Escape
Wait+Screen@20s /[✓✔] Health/
Sleep 0.9s
Type "l"
Sleep 1s
Type "m"
Sleep 1.3s
Type "m"
Wait+Screen@15s /DONE +3/
Sleep 1s
# The dialog offers to tell the agent it landed; Esc leaves the board.
Escape

# The other agent finishes meanwhile: its card ticks, in REVIEW.
Wait+Screen@30s /[✓✔] Release/
Sleep 2.5s
