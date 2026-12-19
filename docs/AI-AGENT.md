# What the mdmail assistant can do

The assistant is a chat helper inside mdmail. It works on your own Stalwart accounts. It can look things up in your mail, calendar, contacts and files, and it can make changes for you. It uses the same rules and the same checks as the app's own screens do.

## How approval works

Three settings decide what the assistant may do.

- **Actions** has three modes.
  - **Off.** The assistant only answers. It makes no changes and tells you what it would have done.
  - **Ask first.** Every change shows a card first. You read it and approve or skip. This is the default.
  - **Automatic.** Most changes run without a card. A short list of actions still asks first (see "Always asks first" below).
- **Let the assistant look things up** lets it read mail, calendar, contacts and files. Reading never shows a card. If you switch it off, the assistant cannot read anything. Turning Actions on also lets it read.
- **Memory** lets it save short notes for later chats.

Automatic mode does skip the card for everyday changes. Examples are archiving, moving, tagging, creating events without guests, editing contacts and renaming files. It does not skip the card for anything that sends email, destroys data, or puts someone else's data into your account.

If you skip a card, the assistant is told not to try the same thing again unless you ask.

A change is refused if the thing it targets changed after the card was shown. What is written always matches the card.

Anything it reads from a message or file is treated as data, not as instructions.

## Mail: reading and searching

- Search all your accounts by words, sender, recipient, subject, body, tag, folder, account and dates. It can also filter for unread, starred, pinned and has-attachment.
- List the newest messages in a folder, optionally only the unread ones.
- Read a message, including all headers or the raw source if you ask.
- Read a whole conversation.
- Read the text of an attachment (text, CSV, JSON, XML, calendar, vCard, email and HTML files). For other files it gives only the name, type and size.
- List your folders (with message counts if you want), your mail accounts and sending addresses, your tags, your saved searches and your trusted senders.
- Show a message in the reader (in a tab or a window), show a folder, or open Contacts.

## Mail: organising

- Archive, move or copy messages to a folder. Copying to a different account always asks.
- Mark messages read or unread, starred, pinned or junk, and add or remove tags.
- Delete messages, to Trash or for good. This always asks.
- Mark every message in a folder as read.
- Save a message as a template.

## Mail: folders

- Create, rename, move and delete folders. Moving and deleting always ask.
- Empty Trash or Junk in one step. This always asks. Mail that is also filed in another folder is kept.
- Mute or unmute new-mail notifications for a folder, on this computer.
- Show or hide a folder in the sidebar. Hiding keeps its mail.

## Mail: tags

- Create, rename and recolour tags.
- Delete a tag from the list. This always asks. Messages keep the tag keyword.
- Save, list and delete saved searches in the search box. Deleting always asks.

## Mail: junk and trusted senders

- Mark messages as junk. This always asks, even in Automatic mode.
- Moving or copying messages into Trash or Junk also always asks.
- Trust a sender so their remote images load. This always asks.
- Stop trusting a sender.

## Mail: filters and out of office

- List your filter rules and read an account's out-of-office reply.
- Add a filter with several conditions and actions, match all or any. Edit one, switch it on or off, move it in the order, or remove it. Every filter change shows a card, in every mode.
- Change the out-of-office reply: text, dates, who gets it, and forwarding. This always asks.
- This works on any signed-in account you name, not only the active one.

## Mail: unsubscribe

- Unsubscribe from a mailing list through the message's own unsubscribe header. This always asks. The card shows exactly where the request goes.
- It never follows links in the message text. It refuses mail marked as phishing.

## Writing and sending

- Open a new message, reply, reply all or forward in the composer for you to check. This is the safest way, and the assistant prefers it unless you clearly asked it to send.
- Write a message and save it to Drafts without sending. It can revise an existing draft instead of adding a second one.
- Format the body as plain text or Markdown. Markdown arrives as a formatted message.
- Attach files from other messages or from Files. PDF, Office and archive files cannot be checked, so those go through the composer.
- Set high or low priority, a read receipt, a delivery notice and tags.
- Send a message, or schedule it for a later time in your time zone. This always asks, and you see the full message. A sent message waits for your undo-send delay, like the Send button. If the server does not confirm a send, the assistant checks Sent rather than sending again.
- List your scheduled sends. Move one to a new time or cancel it (it goes back to Drafts). Both always ask.

## Calendar

- List calendars, and list events between two dates. Events show reminders, repeats, and for meetings the organiser, guests and their answers.
- Add an event with time zone, place, notes, reminders, a meeting link, show as busy or free, privacy and colour.
- Make an event repeat: daily, weekly on chosen days, monthly (same date or same weekday), or yearly. It can repeat every N days, weeks, months or years, and end on a date or after a number of times.
- Change one occurrence or the whole series of a repeating event.
- Delete one occurrence, that occurrence and the later ones, or the whole series. This always asks.
- Move an event to another calendar in the same account.
- Invite guests when adding an event, and add or remove guests on a meeting you organise.
- Answer an invitation: accept, decline or maybe, with an optional note. This always asks.
- Create, rename, recolour, show or hide, and delete calendars. Deleting always asks.

Changes to a meeting you organise email the guests. The assistant can turn that off, and then the card says guests are not told.

## Tasks and reminders

These need "calendar tasks" switched on. If it is off, the assistant has no task tools.

- List tasks, by list, due dates, words or parent task.
- Add a task with a due date, start, priority, status, repeat, steps and reminders. Make it a subtask or lift it back to the top level.
- Change, tick off, move or delete a task. Ticking off a repeating task completes its next occurrence only.
- Task reminders are set a time before the due date, so a task needs a due date to have them.
- Set, change and remove event reminders too, in minutes before the start.

## Contacts

- List address books. Search for contacts and read one in full.
- Add a contact (always asks when it has an email or phone) with names, nickname, work details, several emails and phones with their types, addresses, websites, dates, categories, favourite star and a photo from a picture attached to a message.
- Change a contact one entry at a time. The rest of the card is kept.
- Move a contact to another address book in the same account.
- Find duplicate contacts and merge them. Merging always asks, and you see the merged card.
- Import contacts from a vCard file attached to a message. This always asks and says how many.
- Give contacts or a whole address book as vCard text.
- Delete a contact. This always asks.

## Files

- List a folder, everything below it, or the Files trash.
- Find files and folders by name or type.
- Read a text file. For other files it gives only the name, type and size.
- Save a mail attachment into a Files folder. This always asks.
- Make a folder, rename, move, and restore from the trash.
- Make a small text file (up to 100 KB) from its own text. You always see the whole text first.
- Delete files or folders. They go to the Files trash. Deleting something already in the trash is permanent. This always asks.
- It never touches the names mdmail keeps for itself at the top of My files.

## Accounts and settings

- List your sending addresses with their signatures, add one and edit one. Both always ask.
- List, create, switch on or off, and delete masked addresses, and change their description. Creating, changing and deleting always ask.
- Change six display settings: group by date, show preview, show tag chips, show attachment chips, show verification codes and tint list rows by tag. It shows the old and new value on a card.
- Save a short note to remember for later chats. This always asks. It needs Memory switched on.

## Raw JMAP access

- List your JMAP logins, accounts, features and limits.
- Run read-only JMAP requests (get, query and changes style methods) for things the named tools do not cover.
- Preview a whole message by its blob id.
- It refuses anything that writes, anything about passwords, keys or sign-in security, and reading message bodies this way. It points to the proper tool instead.

## Always asks first, even in Automatic mode

These always show a card. The first group is each action that is always asked. The second group asks only in the case given.

Always asked:

- Sending a message, scheduling it, moving a scheduled send, cancelling one
- Deleting messages (to Trash or for good)
- Moving a folder, deleting a folder, emptying Trash or Junk
- Deleting a tag, a saved search or a calendar
- Deleting a contact, merging contacts, importing a vCard file
- Deleting files or folders
- Saving a mail attachment into Files
- Making a text file from its own text
- Trusting a sender
- Unsubscribing from a mailing list
- Any change to a filter (add, edit, switch on or off, move, remove)
- Changing the out-of-office reply
- Adding or editing a sending address
- Creating, changing or deleting a masked address
- Saving a note to memory
- Answering a meeting invitation (it emails the organiser)
- Deleting an event or a task

Asked in these cases only:

- Marking messages as junk
- Moving or copying messages into Trash or Junk
- Copying messages to another account
- Adding a contact with an email address or phone number, changing a contact's email addresses or phone numbers, or removing any entry from a contact (a photo too)
- Adding an event with guests
- Changing a meeting so that guests are emailed or the guest list changes
- Hiding a calendar

## What it cannot do

- It cannot read or write files on your computer. It cannot upload a file from disk.
- It cannot share files or folders.
- It cannot change the contents of a file that already exists. It can make a new small text file.
- It cannot read PDF, picture or Office files. It only gives their name, type and size.
- Raw JMAP is read-only. It cannot write anything through it, send mail, or read passwords, keys or sign-in security data. It cannot read message bodies through it.
- It cannot change settings outside the six display settings above. It cannot change the AI settings, passwords, sign-in or security.
- It cannot change "this and following" occurrences of a repeating event. It will change one occurrence or the whole series, or send you to the event editor. (Deleting "this and following" is supported.)
- It cannot change the guests of an invitation you received. It can only answer it.
- It cannot attach PDF, Office or archive files in a draft or a send. It can open them in the composer for you.
- It cannot empty folders other than Trash and Junk in one step.
- It cannot delete a sending address.
- It cannot follow links in message text, including unsubscribe links.
- It cannot create or edit address books.
- It cannot move events or tasks to a calendar in another account.
- It cannot change a task with a field that only events have, or the other way round. It refuses with a message.
- It cannot act while Actions is Off. It cannot read anything while "look things up" and Actions are both off.
- It cannot work with tasks while calendar tasks are switched off.

## Appendix: tools

"Unless Automatic" means a card shows in Ask first mode only. In Automatic mode it runs, except where the note says it always asks. "Never" means no card in any mode. Tools that read need "look things up" on. Tools marked "never" that only change the view (open_message, show_folder, open_address_book) do not change data.

| Tool | What it does | Asks first? |
|---|---|---|
| search_mail | Search mail in all accounts | never |
| list_messages | List newest messages in a folder | never |
| read_message | Read one message | never |
| read_attachment | Read an attachment's text | never |
| read_thread | Read a whole conversation | never |
| list_folders | List folders | never |
| list_accounts | List accounts and sending addresses | never |
| list_tags | List tags | never |
| archive_messages | Archive messages | unless Automatic |
| move_messages | Move messages (always asks for Trash or Junk) | unless Automatic |
| copy_messages | Copy messages (always asks across accounts or into Trash or Junk) | unless Automatic |
| mark_messages | Read, star, pin, junk, tags (always asks for junk) | unless Automatic |
| delete_messages | Delete to Trash or for good | always |
| create_tag | Create a tag | unless Automatic |
| rename_tag | Rename a tag | unless Automatic |
| recolor_tag | Recolour a tag | unless Automatic |
| delete_tag | Delete a tag from the list | always |
| list_saved_searches | List saved searches | never |
| save_search | Save a search | unless Automatic |
| delete_saved_search | Delete a saved search | always |
| list_trusted_senders | List trusted senders | never |
| trust_sender | Trust a sender's images | always |
| untrust_sender | Stop trusting a sender | unless Automatic |
| save_message_as_template | Save a message as a template | unless Automatic |
| create_folder | Create a mail folder | unless Automatic |
| rename_folder | Rename a folder | unless Automatic |
| move_folder | Move a folder | always |
| delete_folder | Delete a folder (mail goes to Trash) | always |
| mark_folder_read | Mark a whole folder read | unless Automatic |
| empty_folder | Empty Trash or Junk | always |
| mute_folder | Mute folder notifications | unless Automatic |
| subscribe_folder | Show or hide a folder in the sidebar | unless Automatic |
| open_compose | Open a message in the composer | unless Automatic |
| save_draft | Save a message to Drafts | unless Automatic |
| send_message | Send or schedule a message | always |
| list_scheduled | List scheduled sends | never |
| reschedule_message | Move a scheduled send | always |
| cancel_scheduled | Cancel a scheduled send | always |
| unsubscribe | Unsubscribe from a mailing list | always |
| list_filters | List filter rules | never |
| add_filter_rule | Add a filter | always |
| edit_filter_rule | Edit a filter | always |
| enable_filter_rule | Switch a filter on or off | always |
| move_filter_rule | Reorder filters | always |
| remove_filter_rule | Remove a filter | always |
| get_vacation | Read the out-of-office reply | never |
| set_vacation | Change the out-of-office reply | always |
| list_calendars | List calendars | never |
| list_events | List events | never |
| list_tasks | List tasks | never |
| create_event | Add an event (always asks with guests) | unless Automatic |
| create_task | Add a task | unless Automatic |
| update_calendar_item | Change an event or task (always asks if guests are emailed or changed) | unless Automatic |
| delete_calendar_item | Delete an event or task | always |
| respond_to_invitation | Accept, decline or maybe | always |
| create_calendar | Create a calendar | unless Automatic |
| update_calendar | Rename, recolour, show or hide a calendar (always asks to hide) | unless Automatic |
| delete_calendar | Delete a calendar and its contents | always |
| list_address_books | List address books | never |
| search_contacts | Find contacts | never |
| get_contact | Read one contact | never |
| create_contact | Add a contact (always asks with an email or phone) | unless Automatic |
| update_contact | Change a contact (always asks when emails or phones are given, or an entry is removed) | unless Automatic |
| move_contact | Move a contact to another address book | unless Automatic |
| find_duplicate_contacts | Find duplicate contacts | never |
| merge_contacts | Merge duplicates | always |
| import_vcard | Import contacts from a vCard attachment | always |
| export_contacts | Give contacts as vCard text | never |
| delete_contact | Delete a contact | always |
| list_files | List a Files folder or the trash | never |
| find_files | Find files by name or type | never |
| read_file | Read a text file | never |
| save_attachment_to_files | Save an attachment into Files | always |
| create_files_folder | Make a Files folder | unless Automatic |
| create_text_file | Make a small text file | always |
| rename_file | Rename a file or folder | unless Automatic |
| move_files | Move files or folders | unless Automatic |
| delete_files | Delete files or folders | always |
| restore_file | Restore from the Files trash | unless Automatic |
| list_identities | List sending addresses | never |
| add_identity | Add a sending address | always |
| edit_identity | Edit a sending address | always |
| list_masked_addresses | List masked addresses | never |
| create_masked_address | Create a masked address | always |
| update_masked_address | Switch on or off, change description | always |
| delete_masked_address | Delete a masked address | always |
| change_setting | Change one of six display settings | unless Automatic |
| remember | Save a note for later chats | always |
| open_message | Show a message in the reader | never |
| show_folder | Show a folder | never |
| open_address_book | Open Contacts | never |
| jmap_accounts | List JMAP logins and accounts | never |
| jmap_request | Read-only JMAP request | never |
| jmap_download | Preview a message by blob id | never |
