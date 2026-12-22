# Relay (vidpipe)

vidpipe re-publishes videos from the owner's own TikTok channel, or from YouTube, to Facebook Pages the owner manages.

## Language

**Owner**:
The single person who uses vidpipe, owns the **Channel**, and manages the target **Pages**.
_Avoid_: User, customer, account

**Channel**:
The **Owner**'s own TikTok account, the main source of videos. YouTube videos can be pasted too; they aren't checked against the **Channel**.
_Avoid_: Source account, profile

**Source**:
Where a video is fetched from: YouTube, or TikTok (on hold). Each Source is a link parser plus a fetcher.
_Avoid_: Provider, platform, origin

**Destination**:
Where a video is published. Today only a Facebook **Page**.
_Avoid_: Provider, target

**Page**:
A Facebook Page the **Owner** manages and can publish to.
_Avoid_: Account, profile, target

**Reel**:
A short vertical video published to a **Page** in Facebook's Reels format; the preferred way to publish.
_Avoid_: Short, story

**Page Video**:
A regular video post on a **Page**, used when a video doesn't meet the **Reel** limits.
_Avoid_: Post, feed video

**Description**:
The text of a TikTok post, hashtags included, or a YouTube video's title and description, carried over as the text of the **Reel** or **Page Video**.
_Avoid_: Caption (reserved for on-screen subtitles), title

**Job**:
One TikTok or YouTube video's trip from a pasted link to a published **Reel** or **Page Video**. Jobs wait in the **Queue**.
_Avoid_: Task, item, upload

**Queue**:
The ordered list of **Jobs**, processed one at a time.
_Avoid_: Batch, list

**Review**:
The stop in a **Job** where the **Owner** previews the video, edits the **Description**, and confirms the **Page** before publishing.
_Avoid_: Approval, draft

**Default Page**:
The **Page** a new **Job** targets unless the **Owner** changes it during **Review**.
_Avoid_: Main page, primary page

**Short Drama**:
TikTok's separate episode format for drama series. It's not supported yet and is planned as its own feature.
_Avoid_: Series, episode (when meaning ordinary videos)

**History**:
The record of every finished **Job**, used to show past posts and to warn about duplicates on the same **Page**.
_Avoid_: Log, archive

**Library**:
The local folder holding the original downloaded videos, kept after publishing, with a size cap set by the **Owner**.
_Avoid_: Cache, downloads

**Stage**:
One step of a **Job**: Fetch, then any **Transforms**, then **Review**, then Publish.
_Avoid_: Phase, step

**Transform**:
A **Stage** between Fetch and **Review** that adapts the video, its **Description** or its **Cover** for the **Page**'s Khmer-speaking audience, such as a dub or a translation.
_Avoid_: Filter, plugin, processor

**Instructions**:
The **Owner**'s standing guidance for one **Transform**, such as a tone or a hashtag to always include, followed on every **Job**.
_Avoid_: Prompt, settings

**Rewrite**:
At **Review**, the **Owner** tells the **Engine** how to change the **Description** ("make it shorter") and the new text replaces it, as an edit would.
_Avoid_: Regenerate, re-prompt

**Engine**:
What runs one step of a **Transform**: either a **Local Model** or a **CLI Agent**. A **Dub** uses both: a **CLI Agent** translates, **Local Models** hear and speak.
_Avoid_: Provider, backend, AI

**Local Model**:
An AI model running on the **Owner**'s Mac. It's the only **Engine** that can produce voice for a dub.
_Avoid_: Offline model, LLM (when meaning any engine)

**CLI Agent**:
A command-line AI agent the **Owner** already uses, such as Claude Code, run in the background as an **Engine**.
_Avoid_: Cloud model, API

**Dub**:
A **Transform** that replaces the speech in the video with Khmer speech, keeping the original music and effects. A line too long for its moment is reworded shorter, never sped up.
_Avoid_: Voice-over (the original voices stay audible underneath), translation (that's the **Description**)

**Cover**:
The still image shown for a **Reel** or **Page Video** before it plays. Facebook picks it for now; a future **Transform** will design it.
_Avoid_: Thumbnail, poster
