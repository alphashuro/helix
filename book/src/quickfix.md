## Quickfix list

The quickfix list collects locations in a buffer, so that you can step through them one by one or edit them together. It can be filled with:

| Command                            | Content                                                                                    |
| ---                                | ---                                                                                        |
| `:quickfix-diagnostics`            | Diagnostics of the current buffer                                                          |
| `:quickfix-workspace-diagnostics`  | Diagnostics of the workspace                                                               |
| `:quickfix-changes`                | Version control changes of the current buffer                                              |
| `:quickfix-workspace-changes`      | Version control changes of all files. Files whose changes are all staged are not included  |
| `:quickfix-global-search <regex>`  | Matches in the workspace. Without a pattern the last search, for example `Space-/`, is used |

The list also opens by itself when a language server changes multiple lines and you can't see all of them, see [below](#reviewing-changes).

Use these commands to navigate the list, from any window:

| Command                        | Short | Vim              | Description                                 |
| ---                            | ---   | ---              | ---                                         |
| `:quickfix-next [count]`       | `:qn` | `:cnext`, `:cn`  | Go to the next item                         |
| `:quickfix-previous [count]`   | `:qp` | `:cprev`, `:cp`  | Go to the previous item                     |
| `:quickfix-first`              |       | `:cfirst`        | Go to the first item                        |
| `:quickfix-last`               |       | `:clast`         | Go to the last item                         |
| `:quickfix-open`               | `:qo` | `:copen`         | Open or focus the quickfix window           |
| `:quickfix-close`              | `:qc` | `:cclose`        | Close the quickfix window, the list is kept |

`:quickfix-global-search` is also available as `:grep`. Unlike in Vim everything after the command is the pattern, there are no file arguments.

In the quickfix window `Enter` opens the item under the cursor. The window shows 20 lines, or less if the terminal is small.

### Editing

The list is a regular buffer with one `path:line:column: text` item per line. Delete lines to remove items from the list; this never changes the files they refer to. The location can't be edited, only the text after it. Changes to a location are ignored, also when they are part of a larger edit with multiple cursors.

Search results and added or modified lines in version control changes show the line of the file. Edit the text after the location and use `:write` in the quickfix window to write the changed lines back to their files. If any of these lines changed since the list was created nothing is written. Files that already had unsaved changes are updated but not saved.

Other items, such as diagnostics, show a message. Changes to these are only kept in the list.

### Reviewing changes

Renaming a symbol, code actions and moving a file with `:move` can change lines in many files. If multiple lines change, some of them in other files than the current one, and at least one of the changed lines is not visible, all of them are shown in the quickfix list. Changes that only affect the current file don't open the list.

Nothing is saved yet at this point. Use `:write` in the quickfix window to save all files in the list, including any other unsaved changes in them. If you remove all lines of a file from the list its changes are kept in the buffer, but it isn't saved. Writing the list doesn't format the files.

Changes of further operations are added to the list until it is saved. Code actions that run on save don't open the list.

### Key bindings

`]q` goes to the next and `[q` to the previous item. The other commands are not bound to keys by default. For example:

```toml
[keys.normal."]"]
Q = ":quickfix-last"

[keys.normal."["]
Q = ":quickfix-first"
```
