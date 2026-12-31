# What users can do

Every action in the app, with the request behind it, what it changes, and the test that would fail
if it stopped working. Use it as a checklist when something is added or changed.

- All addresses start with `/api/v1`. They are defined once, in `shared/src/paths.rs`, and the types
  of requests and answers in `shared/src/types.rs`.
- **Session** means: only with a valid access token in a cookie. Everything but `GET` also needs the
  CSRF token of that session in a header and a permitted `Origin`.
- Errors always have the form `{"error": CODE, "message": TEXT, "details": …}`. The codes are in
  `shared/src/error_code.rs`.
- Tests: `api/…` are in `backend/tests/api`, `specs/…` and `production/…` in `tests/e2e`.

## Accounts

| Action | In the app | Request | Who | Request → answer | Effect | Tests |
| --- | --- | --- | --- | --- | --- | --- |
| Create an account | `Register` | `POST /auth/register` | Anyone, if enabled. Limited per address | `RegisterRequest` → `AuthResponse` | One transaction: `users`, `user_storage` with the quota, `sessions` | `api/accounts::registration_is_checked_and_happens_completely_or_not_at_all`, `specs/accounts: register, sign out and sign in with the email address` |
| Sign in | `Login` | `POST /auth/login` | Anyone. Limited per address | `LoginRequest` → `AuthResponse` | New row in `sessions`, three cookies | `api/accounts::register_sign_out_and_sign_in_by_email`, `…::wrong_credentials_do_not_tell_who_has_an_account`, `…::guessing_passwords_is_slowed_down`, `specs/accounts: signing in leads to the address that was asked for` |
| Open or reload the app | `App`, before anything else is loaded | `GET /auth/session` | Anyone | → `SessionInfo` | None | `api/accounts::tokens_only_travel_in_protected_cookies`, `specs/files: folders in folders` |
| Open the address of Vercel | `boot.js`, before the app is loaded | None | Anyone | – | Leads to the same page on the server, if `AR3MIS_SERVER_URL` was set for the build | `specs/accounts: the address of Vercel leads to the server` |
| Stay signed in | `Api::send`, once for all requests that need it | `POST /auth/refresh` | Refresh token | → `AuthResponse` | Refresh token is replaced. If a used one appears again, the session ends | `api/accounts::an_expired_access_token_can_be_renewed`, `…::refresh_tokens_are_used_once`, `specs/accounts: the session is renewed without anybody noticing` |
| Sign out | `Dashboard`, `OpenShare` | `POST /auth/logout` | Anyone | → `204` | `sessions.revoked_at`. The app forgets everything about the user | `api/accounts::register_sign_out_and_sign_in_by_email`, `specs/accounts: register, sign out and sign in with the email address` |
| Change name or email address | `ProfileForm` | `PATCH /auth/me` | Session, and the password for another address | `UpdateProfileRequest` → `UserResponse` | `users` | `api/accounts::account_details_can_be_changed`, `specs/accounts: name and address can be changed` |
| Change the password | `PasswordForm` | `POST /auth/change-password` | Session and the current password. Limited per account | `ChangePasswordRequest` → `204` | `users.password_hash`. All other sessions end | `api/accounts::changing_the_password_ends_all_other_sessions`, `specs/accounts: changing the password signs out everywhere else` |
| See where one is signed in | `Sessions` | `GET /auth/sessions` | Session | → `[SessionResponse]` | None | `api/accounts::sessions_can_be_listed_and_ended` |
| Sign out another device, or all others | `SessionItem`, `Sessions` | `DELETE /auth/sessions/{id}`, `DELETE /auth/sessions` | Session, only own ones | → `204` | `sessions.revoked_at`, effective at once | `api/accounts::sessions_can_be_listed_and_ended`, `specs/accounts: a lost device can be signed out` |
| Ask for a new password | `ForgotPassword` | `POST /auth/forgot-password` | Anyone. Limited | `ForgotPasswordRequest` → `MessageResponse`, the same for unknown addresses | `password_reset_tokens` (only a hash), email. `503` if no mail server is set up | `api/accounts::a_forgotten_password_can_be_replaced_with_a_link`, `…::password_recovery_without_a_mail_server`, `specs/accounts: a forgotten password is replaced with the link from the email` |
| Choose it with the link | `ResetPassword` | `POST /auth/reset-password` | Token from the email, once, for 30 minutes. Limited | `ResetPasswordRequest` → `204` | `users.password_hash`, token used. All sessions end | The same |

## Files and folders

| Action | In the app | Request | Who | Request → answer | Effect | Tests |
| --- | --- | --- | --- | --- | --- | --- |
| Look into a folder, page through it | `Folder`, `Listing`, `Breadcrumbs`, `Pager` | `GET /files?parent_id=&page=&page_size=` | Session, own folders | → `FolderListing` | None | `api/files::folders_can_be_browsed`, `specs/files: folders in folders`, `… long lists have pages`, `… returning to the app shows what has changed on other devices` |
| Create a folder | `NewFolderDialog` | `POST /files/folder` | Session | `CreateFolderRequest` → `FileEntry` | `files` | `api/files::names_are_unique_within_a_folder`, `specs/files: names have to be valid and unique` |
| Rename | `RenameDialog` | `PATCH /files/{id}` | Session, own items | `UpdateFileRequest` → `FileEntry` | `files.name` | `api/files::items_can_be_renamed_and_moved`, `specs/files: rename, move, delete, restore and remove` |
| Move, also to the top level | `MoveDialog` | `PATCH /files/{id}` with `parent_id` | Session, own items. Not into itself or below | `UpdateFileRequest` → `FileEntry` | `files.parent_id` | The same |
| Move to the trash | `DeleteDialog` | `DELETE /files/{id}` | Session, own items | → `204` | `files.deleted_at` for the item and everything inside. Shares end for good. The content still counts towards the quota | `api/files::deleted_items_can_be_restored_until_they_are_removed`, `api/shares::deleting_a_file_ends_its_shares_for_good` |
| See the trash | `TrashPage` | `GET /files/trash` | Session | → `PaginatedResponse<TrashEntry>` | None | `specs/files: a deleted folder comes back with everything inside` |
| Restore | `TrashItem` | `POST /files/{id}/restore` | Session, own items | → `FileEntry` | `files.deleted_at`. Gets a number if the name is taken, and goes to the top level if its folder is gone | The same |
| Delete for good, or empty the trash | `TrashPage` | `DELETE /files/{id}/permanent`, `DELETE /files/trash` | Session, own items in the trash | → `204` | Rows and quota in one transaction, then the content on the disk. What cannot be removed at once is repeated | `api/files::old_trash_is_emptied_and_failed_removals_are_repeated` |
| Download | `Item` | `HEAD`, then `GET /files/{id}/download` | Session, own files | → the content, also in parts (`Range`) | None. Streamed from the disk | `api/uploads::downloads_have_the_right_name_and_can_be_continued`, `…::large_files_do_not_need_much_memory`, `specs/uploads: files come back exactly as they were` |
| See how much is used | `Usage` | `GET /files/quota` | Session | → `StorageQuota` | None | `api/files::deleted_items_can_be_restored_until_they_are_removed` |

## Uploads

A file is sent in chunks of the size that the server announces. The server only confirms a chunk
when it is on the disk.

| Action | In the app | Request | Who | Request → answer | Effect | Tests |
| --- | --- | --- | --- | --- | --- | --- |
| Choose files or drop them | `FileButton`, `Folder` | `POST /uploads/initiate` | Session | `UploadInitiateRequest` → `UploadInitiateResponse` | `upload_sessions`, reserves quota | `api/uploads::limits_are_checked_before_anything_is_sent`, `…::an_empty_file_is_a_file`, `specs/uploads: what does not fit is refused before it is sent`, `… files can be dropped into a folder` |
| Send a chunk | `UploadList` shows the confirmed bytes | `POST /uploads/{id}/chunk?chunk_number=N`, the raw bytes | Session, own upload | bytes → `ChunkReceipt` with the SHA-256 | File in `.uploads/`, then a row in `upload_chunks` | `api/uploads::only_the_announced_chunks_are_accepted`, `…::many_requests_for_the_same_chunk_at_once`, `…::a_failed_disk_write_is_not_acknowledged` |
| Continue after an interruption | `UploadRow`, after a reload with the same file | `GET /uploads`, `GET /uploads/{id}/status` | Session, own uploads | → `[UploadStatusResponse]` | None | `api/uploads::a_file_survives_interruptions_and_restarts_byte_for_byte`, `specs/restarts` |
| Finish | Automatically | `POST /uploads/{id}/complete` | Session, own upload | `UploadCompleteRequest` → `FileEntry` | Chunks are joined in a temporary file and compared with every checksum. The file gets its final name, then the row in `files` is committed. Can be repeated | `api/uploads::a_failing_database_leaves_no_phantom_file`, `…::damage_on_the_disk_is_noticed_and_repaired` |
| Decide about a taken name | `UploadRow` | `POST /uploads/initiate` with `on_conflict` | Session | As above | The upload is refused, or keeps both files and gets a number. Nothing is ever overwritten | `specs/uploads: a taken name is noticed and both files can be kept` |
| Pause, continue, cancel | `UploadRow` | `DELETE /uploads/{id}` for cancel | Session, own upload | → `204` | Chunks and reserved quota are released. Abandoned uploads expire after 48 hours | `api/uploads::uploads_can_be_cancelled_and_expire`, `specs/uploads: pause, resume and cancel` |

## As an app

Browsers can install the website as an app, described by `frontend/manifest.json`. `frontend/sw.js` runs
next to it and answers some requests before they reach the server.

| Action | In the app | Request | Who | Request → answer | Effect | Tests |
| --- | --- | --- | --- | --- | --- | --- |
| Install it | `Install`, or the menu of the browser | None | Anyone, with HTTPS | – | None on the server | `specs/app: browsers have what they need to install the app`, `… the installed app has a window of its own`, `… the settings offer to install the app` |
| Share files with it from another app | `sw.js`, then `Incoming` | `POST /receive-files`, not under `/api/v1`. Only reaches the server if the browser does not have `sw.js` any more | Anyone, also other websites. So nothing is uploaded before the user agrees | Form with `files` → `303` to the app, which asks `sw.js` for them. If it does not have them, the app says so | None before that, and then the same as for chosen files | `specs/app: shared files are uploaded to the folder that the user opens`, `… shared files wait for the user to sign in, but not for the next one`, `… files that are shared without a connection are not lost`, `… the app says when shared files got lost` |
| Open it without a connection | `sw.js` | Any page | Anyone | → a page that says so | None | `specs/app: without a connection there is a page that says so` |

## Sharing

A link looks like `https://cloud.example.com/share#TOKEN`. What follows the `#` is not sent to any
server by the browser. The app sends the token only to the API, and Caddy leaves it out of its log.

| Action | In the app | Request | Who | Request → answer | Effect | Tests |
| --- | --- | --- | --- | --- | --- | --- |
| Share a file with one person or everybody, with or without an end | `ShareDialog` | `POST /shares` | Session, own file | `CreateShareRequest` → `ShareResponse` | `shares` | `api/shares::impossible_shares_are_refused`, `specs/sharing: with one person`, `… with everybody who has the link` |
| Copy the link | `LinkField` | | | | | `specs/sharing: the link can be copied` |
| See what one has shared or received | `Shares`, `ShareDialog` | `GET /shares`, `GET /shares/received` | Session | → `[ShareResponse]`, `[ReceivedShareResponse]` | None | `specs/sharing: with one person` |
| End a share | `ShareItem` | `DELETE /shares/{id}` | Session, own share | → `204` | `shares`, effective at once | `api/shares::anyone_can_download_through_a_public_link_until_it_is_revoked` |
| Open a link | `OpenShare` | `GET /shares/access/{token}` | Whoever the share is for. The answer to others says why not | → `SharedFileResponse` | None | `api/shares::only_the_recipient_can_open_a_private_share`, `…::shares_expire` |
| Download from a link | `OpenShare`, `Received` | `GET /shares/access/{token}/download` | The same, checked again | → the content | None | `production/installation: a file goes from one person to another over HTTPS` |

## Without the app

| What | Where | Tests |
| --- | --- | --- |
| Health report, `200` or `503` | `GET /health`, `GET /api/v1/health` | `api/operations::health_says_what_is_wrong_with_the_right_status`, `production/installation: says what is wrong while the database is away` |
| Accounts, reset links, quotas, comparing the database with the disk | Commands of `ar3mis-cloud`, see the README | `api/operations::administration_on_the_command_line` |
| Conversion of a FastAPI database | `ar3mis-cloud upgrade-legacy` | `api/legacy`, `production/upgrade` |
| Backup and restore | `scripts/backup-all.sh`, `scripts/restore.sh` | `production/installation: a backup brings back what was lost since` |

The table `activity_log` only holds entries of the former versions. Nothing writes to it.
