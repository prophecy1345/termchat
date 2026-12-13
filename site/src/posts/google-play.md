---
title: "termchat.app is on Google Play"
description: "After two refusals and about seven weeks of closed testing, Google approved termchat.app for production. The Play build is the same app as the APK on GitHub: same signature, no Google services, no trackers."
date: 2026-12-08T20:00:00Z
lang: en
---

termchat.app is now on [Google Play](https://play.google.com/store/apps/details?id=app.termchat). Search for it, tap Install, and updates come by themselves. 0.66, with group profiles, is the first version there.

## Why it took a while

A new personal developer account can't publish straight away. Google asks for a closed test first: at least 12 testers who keep the app for 14 days in a row. The test started in October. The first application came back with "needs more testing", and so did the second. Each refusal restarted the 14-day count. The third one, with real reports from testers and the releases that fixed them, went through today.

The testers were people from Reddit test-for-test swaps, Threads and a testers' group. Some of them wrote back: they wanted a welcome tutorial, clearer setup and more languages. Those are on the list.

## What is the same

The Play build is the same app as the APK on the [releases page](https://github.com/prophecy1345/termchat.app/releases), signed with the same key. It still uses no Google services, no analytics and no trackers. Messages arrive over the app's own background connection, or through UnifiedPush if you turn on wake-ups. Google Play only delivers the file.

The Data safety form says what is true for the whole app: the relay keeps public keys, prekeys and the encrypted queue, nothing about you. The [privacy page](/privacy/) has the details, and how to delete everything.

## Other ways to install

If you'd rather not use Google Play, nothing changes: the APK stays on GitHub with every release, and the F-Droid build is still waiting in their review queue. The [install guide](/#install) has all of them.
