# The pull-request clip: prs.tape's board in a third of the time, at the
# README's cell size. The board merges through pull requests and has a column
# for each environment; a stand-in GitHub (forge.py) is behind it. The crown
# keeps its own column, CROWN, under TODO. One
# card's pipeline passes and it moves to REVIEW, a teammate merges it and it
# goes on to STAGING and PRODUCTION as the merge is deployed. A worker's
# pipeline fails; the crown hears it and sends the worker back. Nothing is
# typed until the end: ^h on the card that reached production lists its
# pull request, its pipeline, its review and where it is deployed. Run
# through record.sh, never alone:
#
#   assets/demo/record.sh pull-requests

Output pull-requests.gif

Set Shell "bash"
Set FontFamily "JetBrains Mono,JetBrainsMono Nerd Font Mono,Menlo,monospace"
Set FontSize 14
# 136 x 30 cells, not the other clips' 120: five open columns need 136
# (26 each, a gutter between and a pad at each side), and TODO stays open
# here because the crown's column is stacked under it.
Set Width 1282
Set Height 590
Set Padding 12
Set Framerate 24
Set TypingSpeed 55ms
Set CursorBlink false
Set Theme { "name": "graphite", "background": "#131417", "foreground": "#E9E7E1", "cursor": "#F1EFE9", "selection": "#272B31", "black": "#131417", "red": "#D5809A", "green": "#6FBFB0", "yellow": "#F0A93A", "blue": "#46ACFC", "magenta": "#D182DA", "cyan": "#00BCB9", "white": "#E9E7E1", "brightBlack": "#5E5B55", "brightRed": "#F47A7A", "brightGreen": "#7EB850", "brightYellow": "#BAA601", "brightBlue": "#00B8D8", "brightMagenta": "#9697FF", "brightCyan": "#20C188", "brightWhite": "#F1EFE9" }

Hide
Type 'cd "$DEMO_REPO" && clear && exec python3 "$DEMO_TERM" "$DEMO_MESIMON"'
Enter
# The board is up once the crown's card is drawn.
Wait+Screen@20s /♛ Ship 1\.1/
Show

# Two workers at work, a pipeline running, cards in every environment.
Sleep 3s

# A worker's pipeline fails; the crown sends it back. Meanwhile a green
# pull request is merged and deployed, to STAGING and then PRODUCTION.
Wait+Screen@40s /Sent T-/
Sleep 1.5s
Wait+Screen@40s /PRODUCTION +[3-9]/
Sleep 1.5s

# ^h on the card that just arrived lists its pull request, pipeline,
# review and deployments.
Type "l"
Sleep 0.25s
Type "l"
Sleep 0.25s
Type "l"
Sleep 0.25s
Type "l"
Sleep 0.25s
Type "l"
Sleep 0.9s
Ctrl+H
Sleep 4.5s
Escape
Sleep 1.5s
