# The columns clip: a column is added from a heading, its settings say what
# brings a card in, and a card comes. The board merges through merge
# requests and ends at REVIEW, where "Admin login" waits, merged. `O` on
# REVIEW's heading adds PRODUCTION after it, and the new column's settings
# open at once. Six `j` reach "Moves in when"; `enter` steps it to
# "deployed to", which opens the environment's field, and `production` is
# typed there. The forge then deploys Admin login's merge, and its card
# moves to PRODUCTION on its own. Run through record.sh (`record.sh
# columns`), never alone: the forge is forge.py as `glab`, and deploys once
# the board has a column waiting for production.
#
# The settings list is taller than the take's 30 rows and scrolls with the
# cursor.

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
# The board is up once the agent seed.py started is spinning and the forge
# was read: Admin login's card carries its merge request.
Wait+Screen@20s /[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] Rate/
Wait+Screen@20s /!40/
Show

# The board: three columns, the last one REVIEW.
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
Type "PRODUCTION"
Sleep 0.5s
Enter
Wait+Screen@5s /COLUMN ∙ PRODUCTION/
Sleep 1.4s

# Down to COMING IN's Moves in when. Enter steps it; at "deployed to" the
# environment's field opens.
Type@90ms "jjjjjj"
Sleep 0.8s
Enter
Sleep 0.45s
Enter
Sleep 0.45s
Enter
Sleep 0.45s
Enter
Sleep 0.7s
Type "production"
Sleep 0.6s
Enter
Wait+Screen@5s /deployed to production/
Sleep 2s
Escape

# The merge is deployed, and its card goes to PRODUCTION.
Wait+Screen@30s /PRODUCTION +1/
Sleep 3.5s
