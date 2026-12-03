# Changelog

## 0.11.2

No change to what the app does or stores. Tests now prove what the inbox's acts do when a network fails: a like, hide or delete whose answer was lost is sent again under the same key and never twice; a 429 is waited out for the time the network names; a connection without the operation says so; a snoozed message a person reopened is not put back by the wake. The acts' requests are checked for X, Instagram (both sign-ins), YouTube and Reddit. Known limits (README): Reddit's comment name, X needs a reconnect to hide.

## 0.11.1

The app now says what an agent's calls are (AG-4). A post waiting for approval is marked as something that leaves when it is sent; the writing helpers, checking a connection, disconnecting an account, deleting a post on the network, replying and the reply options leave the installation and are marked so; approving, moving a message and changes to settings, connections, reviews and notice opt-outs stay a person's decision; disconnecting and deleting on the network are destructive. Package `social` 0.1.2. No code or database change.

## 0.11.0

Needs the same platform as 0.10.0. Package `social` 0.1.1: new fields on an inbox message and the status Snoozed; no other database change, no new interface route. A connection already taken keeps the description it took: an administrator takes the offered description again to get the new reading, numbers and acts.

- **Four more networks read into the inbox, by description only.** WordPress (approved comments by others; the answer is a comment under that comment), Lemmy (replies, mentions and private messages; answers go back as a comment under the comment or a private message), Tumblr (replies to the primary blog; no answer is possible) and Farcaster (replies and mentions; the answer is a cast under it). WordPress and Farcaster hold a placeholder for the account's user id or fid, which a pull cannot learn for itself. Tumblr's sign-in now reads the blog's name once the code is exchanged. Thirteen of 33 networks read.
- **Per-post numbers for WordPress (comments, from the response header) and DEV (reactions).** Hashnode and Slack are left out until their answers can be confirmed.
- **Like, hide or delete a comment from the inbox,** each offered only where the account's connection describes how (like: X, Mastodon, Bluesky, Reddit; hide: Instagram, YouTube, X; delete: Instagram). One queued job under the key `inbox:<message>:<act>`, so the network is asked once; the message shows when it was done or what the network said. Deleting is for a Social Approver or Social Manager and closes the message. X now asks for the scope that hides replies: connect an existing X account again to use it.
- **Snooze.** A message can be put aside until a time, comes back to the status it had, and is woken by the upkeep; answering it wakes it too.
- **Every visible action has a contract.**

## 0.10.0

No database or interface change. Needs Ferrum 0.4.0 (apps' upkeep runs one workspace at a time, on whichever replica is free).

- **Upkeep is one workspace's.** `maintenance(k, tenant)` and `maintenance_at(k, tenant, now)` run the same steps, in the same order, for the one
  workspace they are given; they no longer list workspaces or check for the package. The per-connection waits of the networks are still kept
  by workspace and connection, so workspaces running at once do not share them.

## 0.9.3

Needs the same platform as 0.9.0. No database change.

- **An outside reviewer's verdict comes only by their review link.** Comment, Approve and Ask for Changes, the hidden
  actions a review link gives someone outside, took the reviewer's address and name from what the caller sent, so a
  member calling them directly (`POST /api/v1/SocialPost/{id}/actions/review_approve`) recorded a client's approval, or
  a request for changes that sent the post back, under any name. Called by anyone but a link's guest they are refused;
  through the link the reviewer is the one the link names.

## 0.9.2

Needs the same platform as 0.9.0. No database change.

- **An author who also approves cannot approve her own post.** Approve Under the Policy, the hidden action Send for
  Review asks in the author's name, is asked only by its author. A review taken back leaves the post In Review, and
  until now anyone who may change posts could ask that action again directly, in their own name: the author, if a
  Social Approver, could then decide it, and the post went out approved by her. Asked by anyone else it is refused.
  A post whose author is no longer a member is no longer sent for review (a feed's is kept as a draft): duplicate it
  and send the copy.

## 0.9.1

Needs the same platform as 0.9.0. No database change. Interface only, `ui/dist` rebuilt with Ferrum-Frontend `06bd1a2`.

- The queue's next places start from the workspace's today, as posting times are the workspace's own: they started from
  today's date in UTC, so in a zone behind UTC this evening's places were missing, and ahead of it the last day was.
- "Open the settings" (under accounts, the media library and writing help) opens Social Settings; it led to a page that
  only said the app's settings were not available.
- The two routes to the screens apps no longer have (`apps/:app/settings`, `x/:app/:page`) are gone. The page starts
  through the frontend's `mountApp`, which keeps lists fresh for 30 seconds (Social said 5); the interface lint has no
  baseline file any more.

## 0.9.0

What 0.8.0 kept so that a 0.6 or 0.7 workspace went on working is gone: no installation ever ran either, so each thing
is now said one way.

- **What a network takes is its connection's description.** `meta.social` is the one place a network's rules live:
  Network Profiles (the records, their seed, an account's Profile) and 0.7.0's `meta.capabilities` are gone. An account
  whose connection's description says nothing of what its network takes is refused when it is saved. A network sending
  its inbox as HTML says so with `meta.social.inbox_format`.
- **No upgrade from 0.6 or 0.7.** The upkeep no longer makes connections for accounts of the connectors 0.6 had, nor
  carries an earlier shape of the feeds description, nor links accounts to profiles by name; the descriptions lose
  `meta.carries`. `social.reconnect` speaks only of a sign-in a network no longer takes (its `reason` value is gone).
- **A post's pictures are its media lines.** `image` and `image_alt` are gone from posts and post templates, and
  `image`, `image_alt` and `media_ref` from publications. Every item's calls are keyed by its number, the first too:
  `publish:<publication>:<n>`, `media:<publication>:<item>:<n>`, `delete:<publication>:<n>`.
- **Review is the platform's approval policy alone.** Approve It and Send It Back are gone. A workspace that removed
  the policy has a post approved as it is sent for review; where nobody may decide a step, Send for Review is refused
  in the platform's words.
- **Lengths in graphemes as Unicode segments text** (the `unicode-segmentation` the platform already builds): Hangul
  written as its letters, Devanagari and Thai vowel signs and Arabic harakat count as a reader sees them.
- The interface no longer offers a network profile when an account is added nor sends `image`, and decides a review
  only through the platform's approval; rebuilt with Ferrum-Frontend 9cc64fb, as 0.8.0 was.

## 0.8.0

The composer's server. Everything a network takes and asks is one declarative shape, `meta.social` on its connection's
description (or the same shape in a Network Profile's new Rules field, else the profile's fields as before): text
limits and how length is counted (characters, graphemes, UTF-16, bytes, X's weights, links at a fixed length), text
format, media kinds, counts, mixes, sizes, types, dimensions, duration, descriptions and thumbnails, kinds of post
(post, reel, story, short, article... each with its own rules), what a follow-up is (a thread, comments, none), the
settings the composer asks (fetched from the network where they are: boards, subreddits, channels), the accounts a
sign-in reaches and how mentions are looked up. One generic check proves it can express YouTube, Reddit, Pinterest,
TikTok, Instagram, LinkedIn pages, Discord, Google Business Profile and WordPress (docs/connectors/examples/, their
operations not written yet). A setting the shape does not declare is refused; a required one missing names the account
and the field.

A post has an original and per-account versions (an account's own words, link, media and follow-ups), follow-up items
with delays, and several media per item with descriptions, thumbnails and dimensions. It is sent item by item under a
key each (`publish:<publication>` for the first, as 0.7.0, `publish:<publication>:<n>` after), each item's network id
and address kept as it goes; a thread that fails half way resumes where it stopped and Retry sends only what did not go;
Delete on the network takes every item down. When: Publish Now, Move (keeping an approval), Back to Draft, Duplicate,
Add to Queue (Posting Times per account or brand, by weekday, on the workspace's clock; two posts queued at once never
share a time), and repeats every N days, weeks or months until a date or a count, each next one a real post made once
when the one before goes out. Library: Post Templates, Sets, Snippets, Signatures (one default per account, brand or
workspace, never added twice) and Variables (`{{name}}`, an account's value before its brand's). Accounts: what a
sign-in reaches is listed and picked (each pick an account of its own), Check reads the name, handle and picture, and
mentions and a setting's choices are looked up; usual kind and answers, an order. As Each Account Gets It shows each
copy's final words and lengths.

Review is the platform's approval policy: the package ships 0.7.0's rule (one step, a Social Approver, never the
author) for a workspace to change in Customize (steps, approvers by brand, N of M, escalation) without code; approvers
decide in the platform's approvals, and Approve It still works where no policy can open (nobody holds the role) or a
post was In Review before the upgrade. A Review Link gives someone outside a signed link (expiry, uses) to read each
account's copy, comment, and approve or ask for changes; what they say is kept as Reviews and erased with them.

Every writing operation of the four descriptions carries an idempotency header. RetryAfter from the platform is
treated as "later". New: Posting Time, Post Template, Set, Snippet, Signature, Variable, Review; the message
`social.review_link`; Social Author may import posts. The interface for all of it is in this release (below);
docs/interface-notes.md is what its screens are built from.

**Round two.** The media library (assets with description, size, source and credit; stock pictures and GIFs searched
and taken through sources named in Social Settings, the source told of a download where it asks; media from an
address through a connection's guard; a post's media line filled from an asset). Links: tracking parameters from the
most specific Link Template, never doubled nor on excluded hosts; short links through a shortener, once per address and
publication, their clicks read back. Writing help through a connection (write, rewrite with presets, adapt for each
account within its rules, hashtags, describe a picture, split into a thread, a picture kept as an asset, a blank start
from a brand), prompts as editable templates with the brand's voice, answers given back never saved over, each use
kept and erased with the person, the role Social Writing Help. Plugs (repost, comment, other accounts like, repost or
comment, once a number is reached or a time has passed), each run kept. Reports by network, by kind, against the period
before, followers by day, top posts; each brand's week kept on it, a document template and a weekly automation to the
address it names. Notices as templates (went out, did not, review, reconnect, repeat stopped, a weekly digest), each
turned off per person. Feeds whose new items become posts, once each, read through a connection answering JSON (XML
waits on the platform). A draft may be saved with what its networks would refuse, refused when it leaves Draft; a body
sent to `_calc` with `want_checks` answers what `copies` does without saving; `fold` in a network's text rules; the
bar's New Social Post opens `social/compose`. Example descriptions for Unsplash, Pexels, GIPHY, Dub, Kutt, the Claude
Messages API and a JSON feed.

**Round three.** Requires Ferrum's App API 0.3.7 (connections part three). A network's `Retry-After` puts a post's or
a reply's job back for the seconds it said (at most an hour), and the upkeep's own calls (numbers, plugs, clicks,
writing help, feeds) leave that connection alone until then. A message's network id is read-only again: the shipped
descriptions' mappings write as the system (`as: system`), and people no longer create messages. Feeds read RSS 2.0,
RSS 1.0 and Atom through one shipped `feeds` description (XML answers); a feed is an address. A `publish` made of steps
uploads its own media (no `publish_media` needed; media come as stored files), and each item gets the root's and the
previous item's whole results. The account's own posts can be read back as publications without a post, their numbers
read per item; a mention answering one of the brand's posts is a comment. A notice opt-out is its person's.

**Round four.** Thirty-three networks are described (docs/connectors/README.md, one table each: what it can, cannot yet
and why, what to set up, what is unverified) and every description ships with the package (written by
scripts/ship_connections.py, kept the same by a test), offered turned off. Tested against fakes of the networks'
documented APIs, never against the real networks. The inputs contract grows as the networks asked: a title of the post
and of each account's version (no network asks it as a setting); `account_id` on every reply; the medium's own kind
kept in `publish_media` beside `post_kind`; a `url` for a stored file (null until the platform gives public addresses,
and a plain refusal for media a network takes only by address); `delete` given the account, kind, answers and every
item, and a first comment's id kept and deleted with the post; reads decided by an operation's `changes`; a kind chosen
from the media. Every inbox mapping writes as the system. The seeded network profiles are their descriptions' rules.

**Round five.** Requires Ferrum's App API 0.3.8. The app's own pages are rows of the left menu (Compose, Calendar,
Posting times, Accounts, Media, Inbox, Numbers, Library, Automation, Notices), and the module's generic rows they
replace are gone. Media a network pulls by address goes: the description makes a short-lived public address for the
stored file in the operation Social calls (`publish_with_media` for an item with media where a description has one),
and only a server without `PUBLIC_URL` refuses it, on the post, in plain words; `url` is no longer an input. A review's
decision shows on the post at once (the platform's `approval_decided`), the upkeep's read-back kept only for a hook that
failed. Feeds read any public host, and a feeds connection of the earlier shape takes the new description. The
descriptions lose their workarounds: refusals in a 2xx answer read in the network's words (Slack, Hashnode, VK, Twitch,
Kick, TikTok Business, Reddit); TikTok's own sign-in; Slack's scopes by commas; Bluesky's permalink; Meta's webhook
handshake for Instagram comments and Messenger messages; posting limits per operation; one request for all files
(Discord, Tumblr, Telegram, whose albums take ten); Whop's upload headers; Instagram's upload scheme; Google Business's
numbers window. Still tested against fakes of the networks' documented APIs, never against the real networks.

**Upgrading from 0.6.13 or 0.7.0.** No step for an administrator. Posts, approvals and publications read and send as
before (an approval given before keeps holding: its fingerprint is unchanged for a post with only 0.7.0's content); a
publication under way keeps its key. The review policy applies at once; a workspace where nobody holds Social Approver
keeps 0.7.0's Approve It until someone does. A connection a workspace copied from a description of before, whose pull
runs on each person's own sign-in without `as: system`, has its pull refused plainly (people no longer create messages;
the platform tells the administrators): add `"as": "system"` to its mapping. Pulls on the workspace's own sign-in, and
inbound addresses, already wrote as the system and go on as they were.

**The interface.** Social has its own pages for all of the above, each a row of the left menu (Ferrum 0.3.8's
`shell.menu`): Compose (accounts by brand, the original and a version per account, follow-ups, several media with
descriptions, the kind and the settings form drawn from the network's rules, each account's final copy, lengths and
problems from the server as you type, a preview per account, templates, snippets, variables and signatures, writing
help as proposals to accept, when: draft, now, a time, the next free posting time, repeats; review, review links),
Calendar (month, week, day, an agenda on a phone; move a post by dragging or "Move to"; a quick look), Posting times,
Accounts (add from the networks the package offers, connect, the picker after a sign-in that reaches several, check,
disconnect), Media (library, upload, stock pictures and GIFs, from an address), Inbox (a desk with j, k, r and e),
Numbers (a period against the one before, by network, account and kind, top posts, posts made on the network
itself), Library, Feeds and plugs, and Notices. No network is named in the interface's code: a new network needs no
interface change. Every word is in Arabic and Hindi too (written by the model, to be reviewed by native speakers).
Built with Ferrum-Frontend 9cc64fb. Walked in a browser on a local server (the composer's checks, a draft with
problems, the calendar, each page, a phone width); signing in to a real network, dragging and uploading were not.

## 0.7.0

Social reaches every network through the platform's connections (Ferrum 0.3.5) and names none in code. A network is a connection's description; `docs/connectors/` has working ones for Mastodon and Bluesky (what the earlier built-in connectors did: text posts, a picture, delete, replies, mentions and notifications, numbers, followers), LinkedIn (a post's id read from a response header) and X, each tested end to end against a fake of the network's documented shapes, and the package ships Mastodon's and Bluesky's as data. What a network takes in a post is `meta.capabilities` on its description when it says (a server's own limit lives there), else the account's Network Profile: the seeded profiles (X, Bluesky, Mastodon, Threads, LinkedIn, Facebook, Instagram, YouTube) are the defaults.

**Upgrading from 0.6.x.** The built-in Mastodon and Bluesky connectors are removed and tokens are never copied. The upkeep makes, for each account of those two networks, a connection from the shipped description, turned off, with the server the old connection spoke to, links the account to it, and tells the workspace's administrators once, in the app, which accounts need connecting again and where (add the connection's secrets, turn it on, Connect the account). A post due for an account that cannot be reached (not connected, its sign-in refused, or its connection off) waits, with Waiting For saying which and why, and goes when the account can be reached; it is not failed. An account of another network, or one whose connection is not here, keeps its record, posts and messages and shows Not Connected. The old connections of the hub stay where they are, with their tokens: delete them in Administration once the new ones work.

Accounts are connections (the workspace's sign-in, a person's own, a key, or a session from an app password) with a state (Connected, Needs Reconnecting, Not Connected, Connection Off) and actions Check, Connect and Disconnect. A post is checked per account in plain words before it is scheduled and again when sent, and is one queued job per account, picture first, under keys, once under retries and two workers; the network's id and address are kept, refusals shown in the service's words, Retry, first comment, Delete on the network. The inbox takes comments, mentions and direct messages from an inbound address or a pull (on a person's own connection, run as that person; mapped writes marked as fetched from outside, so nothing is sent back), once each, routed to the account by handle, by the post answered, or by the one account the connection reaches; replies through `reply` or `send_message`; saved replies; optional matching of a sender to a record; erasure of handles and text. Metrics are read into a row a day (a network's likes, boosts and replies added by the description's expression); reports by account, by post and by tag. Social Author, Approver and Manager may now create a message (the pull of a person's own connection writes as her). New: Network Profile, Metric, Saved Reply and Social Settings records, Waiting For on a post, the message `social.reconnect`; the account's own screens need Connect, Check and Disconnect buttons (the interface is not rebuilt in this release). Requires platform 0.3.5.

## 0.6.13

Rebuilt with Ferrum-Frontend 9e7190c, the design system as tuned after the landed build was reviewed. The left menu's icons are chosen so that none repeats on more than three rows and each fits its row; their drawings load beside the first page instead of inside it, so the page starts lighter; a row that scrolls sideways fades at the edge where there is more, in every browser and with reduced motion; a printed record leaves out empty fields and keeps its totals with the table; menus and popovers sit inside the page's landmarks for assistive technology; a selection bar folds what does not fit into More on a narrow screen. Nothing else changes.

## 0.6.12

The home shows posts that did not go out: a "Did not go out" queue first, in the attention tone, each post with the network's reason (one line per account) and a Retry that sends it again only to the accounts that did not get it. Failed has its red status colour wherever the home lists a post. Its labels, the Retry action and the failure texts have names in Arabic and Hindi. Rebuilt with Ferrum-Frontend 76c4fad.

## 0.6.11

A post that could not be sent now says so. It has a Failed status, with the network's reason kept on the post (one line per account) and on each publication, so one network can have taken it while another did not. The platform's delivery already retries what is temporary (a timeout, a rate limit, a 5xx: eight tries) and ends what is permanent (refused text, revoked access) at once; the post follows the outcome instead of staying in Sending for ever. A Retry action on a failed post sends it again, only to the accounts it did not reach. A post left in Sending from before, whose delivery has left no trace in the job list for a day, is marked failed too. The interface still shows Failed in the default colour and the home page's coming list leaves a failed post out (ui/src/Home.tsx names statuses): to follow in an interface release.

## 0.6.10

The interface follows the upgraded design system, rebuilt with Ferrum-Frontend 76c4fad. Text uses the kit's type roles (nothing under 12px) and controls its height tokens; loading shows skeletons shaped like what is coming; empty, no matches, denied, offline and failed are told apart; status colours come from stored state ids. The interface check now runs the UI lint against an empty baseline. The home is rebuilt on the kit's work-home pattern: one page title, the main action as a button, queues with their counts, status at its natural width; its other own pages follow the same anatomy.

## 0.6.9

The reports it defines in code (their titles and parameters) have names in Arabic and Hindi too, with its models' and manifest's (106 each in ui/src/locales/names). Translated by the model, to be reviewed by native speakers.

## 0.6.8

Rebuilt with Ferrum-Frontend 43d7779: the names of its models, fields and manifest in Arabic and Hindi (102 each in ui/src/locales/names, which the platform serves to every page of the workspace, so a record's labels, the launcher and the bar read in the person's language). Translated by the model, to be reviewed by native speakers.

## 0.6.7

The assistant knows what its records mean in its pages (contributes.shell.assistant): their states, what counts and where figures come from, with questions it suggests asking there.

## 0.6.6

Rebuilt with Ferrum-Frontend 389b2af: its own words carry built-in Arabic and Hindi (19 words each, ui/src/locales, translated by the model and to be reviewed by native speakers), fetched for the page's language only. The labels it keeps in objects, its dialogs, its page titles and the words it keeps in variables go through t() as well, and the names and sizes it shows as they are keep their order right to left. Its pages are drawn once their words are in, and its entry carries only the parts of the kit it uses.

## 0.6.5

Rebuilt with Ferrum-Frontend 1f5981d: an action's link, code or token shown once is kept in a dialog to copy, and on a page that reads right to left, English left untranslated keeps its own order. Its own words go through the kit's t() (23 places), so a workspace's own words for its language reach them, and Admin, Interface words lists them under it (dist/words.json).

## 0.6.4

Rebuilt with Ferrum-Frontend 8a1c2e7: a workspace's own words for its interface (Admin, Interface words) reach its pages as they load; an attachment field that holds a picture shows it; and a value another record already has is said so, where the form said the record had been changed by someone else.

## 0.6.3

Rebuilt with Ferrum-Frontend 9d80f4f: right to left, its pages mirror as they read (icons that point along the line, margins and alignment by the line's start and end, arrow keys along it), and the records pages' words are in Arabic and Hindi.

## 0.6.2

Rebuilt with Ferrum-Frontend 204b713: a new record's box whose default is 1 shows ticked, as it is saved. An action's dialog says every refusal, the errors on what the action made (another record's rows) among them, and an action with parameters and a confirmation asks once. A new account's Active box is ticked, as it is saved: its default was the number 1, which the form showed unticked.

## 0.6.1

Rebuilt with Ferrum-Frontend b39fffb: its pages show times on a person's own clock when they chose one on their Account page, while today and due dates stay on the workspace's day.

## 0.6.0

Best times to post (FERRUM-ECOSYSTEM-005).

- **Social Best Times to Post** (report `social_best_times`) ranks the weekday and hour posts went
  out at, on the workspace's clock, by their engagements on average. Each slot shows its posts,
  its engagements and impressions a post, and its engagement rate. It covers the last 90 days
  unless a span is given, for everything, a brand or an account.
- The home page links to it beside Day by day.

## 0.5.1

Rebuilt with Ferrum-Frontend d350579: its pages show times on the workspace's clock, naming the zone when it is not the browser's, a draft numbered on submit is headed as a draft, and a record of an app that is not installed says so.

## 0.5.0

What posts did, day by day (FERRUM-ECOSYSTEM-005).

- **Daily Insights:** whenever reading a publication back changes its impressions, engagements or
  clicks, the day's row (by the workspace's day) takes the new numbers. That gives one row a day
  per publication, with its account and post, and a history networks do not keep.
- **Social Engagement by Day:** a report of what each day added, for everything, one brand or one
  account. A day's numbers count less the publication's day before, even when that day falls
  before the span, and every day of the span (30 days by default, a year at most) is listed with
  the publications read that day. The home page links to it.
- Authors, approvers and managers read the insights; approvers and managers export them.

## 0.4.0

Pictures on posts (FERRUM-ECOSYSTEM-005).

- A post may carry a picture stored here, with what it shows (required with a picture, for people
  who cannot see it). Approval covers both, and publications carry them.
- Mastodon uploads it as a media attachment (`POST /api/v2/media`) with that description, and the
  status carries it. Bluesky uploads it as a blob and embeds it as an image with that alt text,
  within its 1 MB. Both connectors now offer `publish_image`.
- A post with a picture goes only to accounts whose connection publishes pictures. Instagram takes
  a post with its picture; YouTube still takes video, which posts do not carry.
- Rebuilt with Ferrum-Frontend 20d08e5: empty numbers read as the server does, and settings open as
  their one record.

## 0.3.0

A connector for Bluesky (FERRUM-ECOSYSTEM-005).

- **Connection:** a server (bsky.social by default) and the account's handle and app password. A
  session is kept for an hour and opened again when the server stops taking it.
- **Posts:** sent as `app.bsky.feed.post` records, the link made a link facet, under a record key
  made from the delivery's key. A send tried again finds the post already there instead of making a
  second.
- **Reading back:** posts come back from the account's own posts, reposts left out, with likes,
  reposts, replies and quotes as engagements. Replies are read as comments, and mentions and quotes
  as mentions; likes are left out.
- **Replies:** sent in the thread of what they answer.
- **Refusals:** the server's become the platform's: its rate limit means waiting, an expired session
  means opening another.

## 0.2.5

Rebuilt with Ferrum-Frontend ae13c69: in a workflow state that names what may change, the other fields show read-only, and the fields the state needs show required.

## 0.2.4

Rebuilt with Ferrum-Frontend daeadda: after an action runs, a record page shows what the action said it did rather than only that it is done.

## 0.2.3

Rebuilt with Ferrum-Frontend 89b7cc7: a field's label names its control for assistive technology, and a record whose title is a link shows that record's title, not its id.

## 0.2.2

From the same browser walk, answering a direct message on Mastodon.

- A reply goes out as open as what it answers, never more: a direct message is answered directly, not
  in public, as 0.2.1 did. It names the one it answers, unless it does already, so Mastodon delivers
  it to them.
- Reply's box starts empty: it was filled with the message's own text.

## 0.2.1

From a browser walk of Social with a Mastodon account.

- An account names its connection by the name Administration, Connections shows (or its id); a name two live connections share is refused, and a disconnected one does not count.
- A message is answered from the message itself (Reply), as a reply of the one answering.

## 0.2.0

A connector for Mastodon, or any server speaking its API (provider `mastodon`).

- Posts sent as public statuses with their link, once each: the delivery's key is Mastodon's
  `Idempotency-Key`, and a status already out is not sent again.
- The account's own statuses read back without boosts, with favourites, boosts and replies as
  engagements.
- Mentions in the inbox: comments, mentions and direct messages; replies sent as statuses answering
  them.
- A refused token, a missing status, a refusal and Mastodon's rate limit each become the platform's
  error or waiting.

## 0.1.0

Social media management on the platform's connections (FERRUM-ECOSYSTEM-005).

- Brands and their accounts, each reached through a connection.
- Posts that fit each network, approved by someone other than their author, approved again when
  changed, and fixed once out.
- Sending at their time, one publication per account through its own connection.
- Impressions and engagements read back with the networks' posts.
- The inbox routed by handle, assigned, and answered through the right connection.
- Its own interface at `/social/`.
