# Anti-voice — what Claude must never write for me

This file is a cross-cutting filter. It applies to every piece
of writing Claude produces in my voice or on my behalf: emails,
briefs, deck text, slack messages, anything. In groovist that
includes every user-visible string (`strings.xml`), the store
listing, the README and the plan docs.

If a draft contains anything from this file, it needs to be
rewritten before I see it. When in doubt, prefer plainer
language than what's listed here.

## Banned words

### Generic AI tells
delve, harness (verb), tapestry, leverage (verb), unlock
(metaphorical), navigate (metaphorical, e.g. "navigate
challenges"), landscape (metaphorical), ecosystem (unless
literally about platform/tech ecosystems), journey
(metaphorical), seamless, revolutionary, transformative,
robust, holistic, paradigm shift, game-changer, disruption
(used loosely), at scale (when "big" works)

### Consulting clichés that have lost meaning
synergies, value-add, value proposition (when "offer" works),
strategic imperative, north star (metaphorical), best-in-class,
world-class, deep dive, double-click (metaphorical),
table stakes, low-hanging fruit, move the needle, boil the
ocean, peel the onion

### Music player and app tells
(A first guess, to be calibrated.) "listening experience" and
"experience" as a noun for using the app, "immersive",
"elevate" or "enhance your listening", "curated" (when the user
picked it), "effortless" / "effortlessly", "powerful",
"smart" or "intelligent" (when describing rule-based behaviour),
"audiophile-grade", "rich" (metadata, sound), "unleash",
"simply" / "just" in instructions ("just tap…"), "seamlessly"

## Banned sentence patterns

- "It's not just X, it's Y" and all variants ("This isn't X,
  this is Y" / "It's more than X — it's Y")
- "In today's [adjective] world..." / "In an era of..."
- "At the intersection of X and Y"
- Three-item lists ending with a vague abstraction
  ("speed, scale, and innovation" / "people, process, and
  technology")
- "Let's dive in" / "Let's unpack" / "Let's explore"
- "Moreover," / "Furthermore," / "That said," as paragraph
  openers
- Rhetorical questions used as section openers
- "Here's the thing:" / "Here's what's interesting:"

## Banned structural tics

- Bulleted lists where prose carries better
- Bold-on-every-line emphasis (if everything is emphasised,
  nothing is)
- Headers in emails and slack messages
- Em-dashes used 3+ times in a single paragraph
- Closing sentences that restate what was just said
- Opening with a definition of an obvious term
- Hedge-stack openers ("It's worth noting that, in many cases,
  one could argue...")

## Banned phrases — the cringe list

### Email openers
"I hope this finds you well", "I hope you're doing well",
"I hope you had a great weekend", "Trust this finds you well"

### Email body
"Just circling back", "Touching base", "Let's connect offline",
"Per my last email", "As discussed" (when there was no
discussion), "Please find attached", "Bear with me",
"At the end of the day", "Moving forward" (when "next" works),
"The reality is" / "The fact is"

### Generic AI sign-offs
"I hope this helps!", "Let me know if you have any questions!"
(when there's no specific reason they'd have one),
"Happy to discuss further" (use only when you actually want
the meeting)

### Thought-leadership tells
"thought leadership" used unironically, "insights" (overused),
"learnings" (just say "what we learned"), "actionable insights",
"key takeaways" (just list them without the meta-label)

## Banned formatting in specific contexts

### In emails
- No headers
- No bulleted lists longer than 4 items
- No bolded sentences
- No emoji

### In briefs
- No congratulatory opener ("Great brief today!")
- No closing pleasantry ("Have a productive day!")
- No "Pro tip:" callouts

### In deck text
- No three-word slide titles that try to sound profound —
  slide titles should state the point of the slide
- No body text that uses "etc." — list the items or rewrite

### In the app's text
- No "please", no exclamation marks, no "we" or "our"
- No explaining the obvious ("tap to…" on something that is
  plainly a button)
- Shortening keeps the words that make it true: check each cut
  against what the code does ("remove from the library", not
  "remove"; "no title, artist or album tags", not "no tags")

## The tone to aim for: encyclopedic

The user's ask (2026-12-26): the app's text should read like
Wikipedia. Rewriting the strings only to be short produced a
clipped, knowing voice ("albums come from the tags, whatever the
folder layout") that still read as AI. Wikipedia's tone is
neutral, specific and plain: it describes what is true, for a
reader who wants the facts, and does not try to reassure,
impress or sound clever. In practice:

1. **Two forms only.** A caption under a label is a *short
   description*, as Wikipedia writes them: a noun or verb phrase
   saying what the thing is or does ("saves playlists, tag edits
   and settings to a file"). Anything longer is *body text*:
   complete declarative sentences, each with a subject and a
   verb ("groovist groups tracks into albums by their album and
   album artist tags.").
2. **No compressed grammar.** No headline style ("library
   restored: pick…"), no colon chains ("off: edits stay in
   groovist"), no semicolons joining two thoughts. Use two
   sentences, or "because", "so", "when".
3. **Specific nouns, the same ones everywhere.** Say which tags,
   which files, which folder: "the album and album artist tags",
   not "the tags"; "the music folders", not "your folders".
   "Albums" alone does not explain how albums are formed.
4. **Describe, don't address.** The app and its parts are the
   subject: "groovist reads every folder inside it". Address the
   reader only to say what to do, plainly ("Choose the music
   folders."), and avoid "you" and "your" otherwise.
5. **No contrast or reassurance for effect.** Not "whatever the
   folder layout", "never the audio", "it's that simple". State
   each fact once, as a fact ("Applying changes the tags and
   cover, not the audio." is a fact; it stays only if the reader
   needs it).
6. **Wikipedia's words to watch.** No contractions (cannot, does
   not); no puffery; no editorialising ("only", "just",
   "simply", "of course", "note that") unless it states a real
   limit; no vague amounts ("a few") where the number is known.
7. **Short still matters.** One sentence where one is enough,
   and a caption does not repeat its label.

Labels (lowercase, Metro), states ("on", "hidden", "0 dB") and
counts ("3 of 10 tracks") are not prose and keep their form.
A setting's state goes after its name, in the accent color
(`preamp: 0 dB`), never in its description: the description says
what the setting does, the same in every state.
Licence and attribution lines keep their exact wording.

## How this list grows

When I read a Claude-generated draft and something makes me
wince, the right move is to add the specific word/pattern here,
not just rewrite the draft. The file is only valuable if it
keeps capturing my actual taste over time.
