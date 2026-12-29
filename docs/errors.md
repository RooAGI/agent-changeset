# Errors

Conflicts, a changed project and a missing approval are results, not errors.
Everything else fails with an error whose `code` stays the same between versions
and languages. In Rust, `Error::code()` returns it.

| Code | Meaning | What to do |
| --- | --- | --- |
| `busy` | files kept changing while they were read | stop what writes to the folder, try again |
| `task_folder_changed` | the task's folder changed during the merge | stop the task's processes, merge again |
| `stale_merge` | the merge is out of date | merge again |
| `unresolved` | conflicts are left, or a file still has markers | fix the files, call `resolve` |
| `cannot_undo` | there is no landing to undo | |
| `unlanded_work` | deleting the store would lose work | land or discard it, or use `force` |
| `exists`, `not_found` | a changeset has this id, or none has | |
| `invalid_id` | not a valid changeset id | use 1 to 64 letters, digits, `-`, `_` or `.` |
| `cannot_link` | a folder of `link` holds project files, or is not a folder | leave the folder in `paths` out |
| `invalid_path` | a path that cannot be used, such as one inside `.git` | |
| `invalid_options` | a setting or argument is wrong or unknown | |
| `unsupported` | the project has submodules or nested repositories | work in it one task at a time |
| `limit_exceeded` | the project is over a limit | exclude files, or raise the [limit](configuration.md#settings) |
| `contents_not_kept` | the versions for a diff have expired or were never kept | |
| `git_missing`, `git_too_old` | git 2.38 or newer was not found | install it, or set `git` |
| `git` | a git command failed | |
| `store` | the store cannot be used, for example because it has another format | |
| `io` | the system refused to read or write a file | |

After any error, the project is as it was or the interrupted operation is repaired
the next time the store is used.
