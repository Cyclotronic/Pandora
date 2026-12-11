# Why This Suite Is Named Pandora

Before you lift the lid on an 8.5-digit multimeter, life at the bench is simple. A 4.5-digit or 6.5-digit meter reads `10.0000 V`, passes its annual check, and lets you finish the board you were actually building.

Then someone sets an HP 3458A on the desk, waits four hours for the chassis to settle, and runs `ACAL ALL`. That is [Pandora's jar](https://en.wikipedia.org/wiki/Pandora%27s_box). Once the seventh and eighth digits come out, they do not go back inside.

The first reading is `+10.000 004 2 V`. Nothing on the bench can tell you whether those `0.42 ppm` belong to the source or to the meter. One reference is an opinion, two references are an argument, and three are the minimum required to take a vote. So a second 3458A arrives, disagrees with the first by `0.7 ppm`, and makes a third unit unavoidable so two healthy `U180` networks can outvote the one drifting at `0.15 ppm/day`.

From there each answer opens two new problems. Brass banana plugs generate `1` to `3 uV/K` against copper posts, so every lead becomes low-thermal tellurium copper and you wait two minutes after touching a lug just to let your thumbprint cool off. Checking a Fluke 5720A or a Datron 4808 calls for a Fluke 732B `10 V` reference, a `742A-10k`, a `742A-1`, a `752A` divider, a `5790A` parked on `RANGE 1000` between runs, and a TCP barometric sensor because a `3 hPa` weather front showed up in the strip chart.

Ukrainian folklore had warnings for this kind of errand long before anyone put an LTZ1000 in a heated can:

- [One-Eyed Likho](https://en.wikipedia.org/wiki/Likho) (*Однооке Лихо*), and the Ukrainian proverb *Не буди лихо, поки воно тихо* ("Do not wake Likho while it is quiet"). In the folk tale, a man whose workshop runs without trouble decides he has never met misfortune, goes out looking for *Likho* out of curiosity, opens the door to its hut, and spends the rest of the story trying to get out again. Running `CAL? 72` on a meter that was already meeting its 1-year specification is the electrical version of knocking on that door.
- [The Fern Flower](https://en.wikipedia.org/wiki/Fern_flower) (*Цвіт папороті*), retold in Mykola Hohol's Ukrainian story [St. John's Eve](https://en.wikipedia.org/wiki/St._John%27s_Eve_(short_story)). At midnight on Kupala night, a seeker walks into the forest after a fiery blossom that promises the power to see every hidden vein of gold beneath the ground. He gets the sight he asked for, and never sleeps through a quiet night afterward. Once you can resolve `50 nV` of air draft across an unguarded terminal, every ceiling vent in the building is visible forever.

In the Greek myth, the one thing left at the bottom of Pandora's jar was hope. In electrical metrology it is more modest: a `CAL? 72` trace holding inside `0.05 ppm` over thirty days, an honest uncertainty budget that separates what the standard knows from what the unit under test claims, and tools that report the exact state of the instruments on the bus without inventing a single digit.
