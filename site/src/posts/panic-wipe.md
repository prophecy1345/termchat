---
title: "A calculator on the home screen, and a wipe in three seconds"
description: "termchat.app 0.83 on Android: the app can sit on your home screen as Calculator or Notes, and holding the chat list title for three seconds erases the phone."
date: 2026-12-16T18:00:00Z
lang: en
---

Most of the time nobody looks at your phone. Sometimes somebody does: at a border, at a checkpoint, at home. The first thing they see is the home screen, and an icon that says termchat.app tells them a private messenger is installed. For some people, that alone is enough to cause trouble.

0.83 adds two things on Android for those moments. Both live in **Settings → Security**, and both stay off until you turn them on.

## App icon

**App icon** offers three choices: termchat.app, **Calculator** and **Notes**. Pick one, and the home screen, the app drawer and the share menu show that name and an icon we drew for it. Notifications take the name too: "Calculator: Updated" instead of "termchat.app: New message".

Android closes the app when the icon changes. Open it again from the new icon. Your account stays unlocked until the usual lock time.

What it does not hide: Android's list of apps and the app info screen still say termchat.app, and so does the store. Android also puts the real app name and icon at the top of every notification, and an app cannot change that. Anyone who taps the calculator sees the termchat.app unlock screen. So the icon hides the app from a glance at the home screen. It will not survive a search of the phone.

A wipe keeps the icon you chose. If a calculator turned back into termchat.app right after a wipe, that would tell more than an icon that stayed the same.

## Panic wipe

termchat.app could already erase itself. The duress password erases everything when you type it at the unlock screen, and **Wipe** in the settings asks you to type `WIPE` or `MOVED`. Neither helps when the app is open and someone is reaching for the phone.

With **Panic wipe** on, press and hold the **termchat.app** title at the top of the chat list. A red bar fills under it. After three seconds the phone is erased the way `MOVED` erases it: keys, contacts, history, settings, notifications and the backups this phone wrote. There is no question to answer and nothing goes over the network, so your contacts are not told. If you let go earlier, nothing happens. With TalkBack, the title has a **Panic wipe** action instead of the hold.

What stays: copies on your contacts' phones, backups you moved somewhere else, your queues on the relay until they expire, and Android's own records, such as usage statistics and the store's install record. The code is public, so whoever takes the phone may know the feature exists. And destroying data after a seizure can be a crime where you live.

[Panic wipe and app icon in the guide](/docs/safety/#panic-wipe-android) · [Threat model](/threat-model/)
