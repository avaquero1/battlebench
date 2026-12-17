# The fixed messages (design 4.7, 4.9)

The runner (`src/runner.rs`) sends these texts and fills in only the facts in `{braces}`. `pack/TASK.md` is the brief
a model reads at the start; the first message of the build is `first.txt` followed by TASK.md.

| File | When |
|---|---|
| `first.txt` | The build's first message: the match id and the side on the first line, then `pack/TASK.md` |
| `break.txt` | Each break (design 4.9). `{result}` is one sentence, for example "you lost. The enemy destroyed you at 0:59.3; it had 40 armour left."; for a round of several battles, the round on points and then one such sentence a battle ("you won it on points, 2 to 1. Battle 1: you won. …"). The match score is in rounds won, and the last line reminds the model of its note (TASK.md item 6) |
| `kept-previous.txt` | Put before the break message when the last break's script failed the check twice (design 4.7) |
| `check-failed.txt` | The one retry after a failed load check (design 4.7) |
| `resume-pause.txt` | A resume after a pause (a provider usage limit on either side: a pause stops both sides' clocks, design 4.2). It says no more, so a side learns nothing of the other side's provider |
| `resume-void.txt` | A resume after a failure on the benchmark's side (design 5.5, `void`) |
