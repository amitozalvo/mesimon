# The columns clip: a column is added from a heading, a column's settings
# give it a rule, and the next card obeys it. `O` on REVIEW's heading adds
# QA after it, and the new column's settings open at once. Enter on IN
# PROGRESS's heading opens that column's settings, where Turn end or plan
# is stepped from REVIEW to QA. The agent at work ends its turn and its card
# moves to QA on its own. Run through record.sh (`record.sh columns`),
# never alone: the stand-in's agent works until the rule is set
# (stub-claude.py, `ruled`).
#
# The settings list is taller than the take's 30 rows and scrolls with the
# cursor; a fifth column leaves DONE as a one-cell spine at 120 cells.

Output columns.gif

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
# The board is up once the agent seed.py started is spinning.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Rate/
Show

# The board: four columns, one agent at work.
Sleep 1.5s

# Two columns right and up, to REVIEW's heading.
Type "l"
Sleep 0.25s
Type "l"
Sleep 0.25s
Type "k"
Sleep 1s

# `O` adds a column after this one. Its settings open as it is made.
Type "O"
Sleep 0.8s
Type "QA"
Sleep 0.5s
Enter
Wait+Screen@5s /COLUMN ∙ QA/
Sleep 2.4s
Escape
Sleep 1.2s

# Two headings left, IN PROGRESS: Enter opens its settings.
Type "h"
Sleep 0.25s
Type "h"
Sleep 0.6s
Enter
Wait+Screen@5s /COLUMN ∙ IN PROGRESS/
Sleep 1s

# Down to GOING OUT's Turn end or plan. Enter steps it to the next column.
Type@70ms "jjjjjjjjjjj"
Sleep 0.9s
Enter
Wait+Screen@5s /Turn end or plan +moves to QA/
Sleep 2s
Escape
Sleep 0.8s

# The agent ends its turn, and its card goes to QA.
Wait+Screen@30s /QA +1/
Sleep 3.5s
