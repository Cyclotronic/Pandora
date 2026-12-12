# Why This Suite Is Named Pandora

Before you lift the lid on an 8.5-digit multimeter, life at the bench is simple. A 4.5-digit or 6.5-digit meter reads `10.0000 V`, passes its annual check, and lets you finish the board you were actually building.

Then someone sets an HP 3458A on the desk, waits four hours for the chassis to settle, and runs `ACAL ALL`. That is [Pandora's jar](https://en.wikipedia.org/wiki/Pandora%27s_box). Once the seventh and eighth digits come out, they do not go back inside.

The first reading is `+10.000 004 2 V`. Nothing on the bench can tell you whether those `0.42 ppm` belong to the source or to the meter. One reference is an opinion, two references are an argument, and three are the minimum required to take a vote. So a second 3458A arrives, disagrees with the first by `0.7 ppm`, and makes a third unit unavoidable so two healthy `U180` networks can outvote the one drifting at `0.15 ppm/day`.

From there each answer opens two new problems. Brass banana plugs generate `1` to `3 uV/K` against copper posts, so every lead becomes low-thermal tellurium copper and you wait two minutes after touching a lug just to let your thumbprint cool off. Checking a Fluke 5720A or a Datron 4808 calls for a Fluke 732B `10 V` reference, a `742A-10k`, a `742A-1`, a `752A` divider, a `5790A` parked on `RANGE 1000` between runs, and a TCP barometric sensor because a `3 hPa` weather front showed up in the strip chart.

## Ukrainian folklore on waking quiet trouble

Ukrainian folk tales had warnings for this kind of errand long before anyone put an LTZ1000 in a heated can:

- [One-Eyed Likho](https://en.wikipedia.org/wiki/Likho) (*Однооке Лихо*), and the Ukrainian proverb *Не буди лихо, поки воно тихо* ("Do not wake Likho while it is quiet"). A blacksmith whose workshop runs without trouble decides he has never met misfortune, goes out looking for *Likho* out of curiosity, opens the door to its hut, and spends the rest of the tale trying to escape with his skin intact. Running `CAL? 72` on a meter that already meets its 1-year specification is the electrical version of knocking on that door.
- [The Fern Flower](https://en.wikipedia.org/wiki/Fern_flower) (*Цвіт папороті*), retold in Mykola Hohol's Ukrainian tale [St. John's Eve](https://en.wikipedia.org/wiki/St._John%27s_Eve_(short_story)). At midnight on [Kupala night](https://en.wikipedia.org/wiki/Kupala_Night), a seeker walks into the forest after a fiery blossom that grants the sight to see every buried vein of gold beneath the ground. He gets the resolution he asked for, and never sleeps through a quiet night afterward. Once you can resolve `50 nV` of air draft across an unguarded terminal, every ceiling diffuser in the building stays visible forever.
- [Kotyhoroshko](https://en.wikipedia.org/wiki/Kotyhoroshko) (*Котигорошко*) and the blacksmith's proof test. Before setting out underground, Kotyhoroshko asks the smith for a heavy iron mace (*булава*), throws it straight into the clouds, catches it on his palm, and rejects the forging because a tiny flake of scale broke loose on impact. The smith has to melt the iron back down and forge it a second time before the campaign starts. Anyone who has aborted a twelve-hour verification run at point forty-two because `DFILT SLOW` caught a door closing down the hall knows that test.
- [Kyrylo Kozhumyaka](https://en.wikipedia.org/wiki/Kyrylo_Kozhumyaka) (*Кирило Кожум'яка*) and the [Serpent's Walls](https://en.wikipedia.org/wiki/Serpent%27s_Walls) (*Змієві вали*). In the Kyivan legend, the tanner and the smith do not slay the dragon on the first swing; they harness it to a heavy iron plow and cut earthen ramparts clear to the sea until the beast exhausts itself in straight furrows. Long-term `U180` drift logging works on the same terms: you cannot stop a reference from aging, so you hitch it to a continuous GPIB schedule and make it draw its own baseline across the calendar.
- [Mavka](https://en.wikipedia.org/wiki/Mavka) (*Мавка*) and [Chuhaister](https://en.wikipedia.org/wiki/Chuhaister) (*Чугайстер*) in Carpathian mountain lore, best known through Lesya Ukrainka's [The Forest Song](https://en.wikipedia.org/wiki/The_Forest_Song) (*Лісова пісня*). A *Mavka* lures travelers off the timber trail with a clean note in the dark until they lose count of the hours, while old *Chuhaister* patrols the ridge to break the spell and send woodcutters back to camp before frostbite sets in. In this suite, the sub-ppm strip chart is the song in the trees, and the hardware safety interlocks (`STBY`, `O0=`, `DEVICE_CLEAR`, and parking the `5790A` back on `RANGE 1000`) play *Chuhaister*.

In the Greek myth, the one thing left at the bottom of Pandora's jar was hope. In electrical metrology it is more modest: a `CAL? 72` trace holding inside `0.05 ppm` over thirty days, an uncertainty budget that separates what the standard knows from what the unit under test claims, and software that reports the exact state of the instruments on the bus without inventing a single digit.

## Credit to xDevs.com

Much of the practical bench craft behind open sub-ppm metrology, from keeping `3458A` `A3` boards alive and tracking `CAL? 72` drift to restoring Fluke `5700A`, `5720A`, `5790A`, and Wavetek / Datron `4808` standards, has been documented in public by Illya Tsemenko (`TiN`) and contributors at [xDevs.com](https://xdevs.com/). Their teardowns, long-term drift captures, and preserved calibration procedures saved countless hours during the design and verification of Pandora:

- [Fluke 5720A Series II repair and calibration notes](https://xdevs.com/fix/hulk)
- [Fluke 5700A multifunction calibrator repair and verification](https://xdevs.com/fix/f5700a)
- [Fluke 5790A AC measurement standard repair and thermal transfer analysis](https://xdevs.com/fix/f5790a/)
- [Fluke 5790A (second unit) repair and verification worklog](https://xdevs.com/fix/f5790a_u2/)
- [Wavetek / Datron 4808 multifunction standard repair and verification](https://xdevs.com/fix/w4808/)
- [HP 3458A 8.5-digit multimeter repair and restoration](https://xdevs.com/fix/hp3458a/)
- [HP 3458A GPIB interface and measurement logging guide](https://xdevs.com/article/hp3458a_gpib/)
- [Life with HP 3458A: long-term drift, ACAL practice, and bench notes](https://xdevs.com/article/life_with_3458/)
