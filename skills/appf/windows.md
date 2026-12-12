# Windows PowerShell 5.1

The other files show Bash commands. PowerShell 5.1 changes quotes, letters and lists on the way to
and from `appf`, often with exit code 0. Use the forms on this page in place of the Bash ones. They
were tested in PowerShell 5.1.

## Start each session with this

```powershell
$OutputEncoding = [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
```

Without it, letters such as `é` reach a page as `?`, and text that you read from a page comes back
wrong.

## Write text

```powershell
appf doc append $page --content='- one more point'
appf doc set-text $page $block -- '- text with a dash'
appf doc rm-block $page -- -abcdefghi

'- one','- two' | appf doc append $page                            # several lines
'he said "hi there"' | appf doc set-text $page $block -            # text with double quotes
```

- **Text with `"`, or with several lines, goes through the pipe.** In an argument the quotes are lost:
  `--content='say "hi" now'` stores `say hi now`.
- Send a file with `--file F`. `Get-Content F | appf ...` damages letters such as `é`.
- Check that a variable has a value before you use it. An empty one vanishes from the command, and
  the next argument takes its place.
- In a function of your own that passes `@args` on, write `'--'` with quotes.

## Write and save files

```powershell
[IO.File]::WriteAllText("$PWD\new.md", $text, (New-Object System.Text.UTF8Encoding $false))
```

Make every file for `appf` this way. `Set-Content -Encoding UTF8` and `Out-File -Encoding utf8` put
an invisible mark at the start, which lands in the page and spoils a heading on the first line. `>`
writes UTF-16, which `appf` refuses.

To save the text of a page as a file:

```powershell
$text = (appf doc get $page) -join "`n"
if ($LASTEXITCODE) { 'doc get failed' } else {
  [IO.File]::WriteAllText("$PWD\page.md", $text, (New-Object System.Text.UTF8Encoding $false))
}
```

## JSON in `--cell`

Put `\"` for each quote, and a space after the first brace:

```powershell
appf db row set $db $row --cell 'Steps={ \"check\":[\"first task\"],\"add\":[\"third task\"]}'
appf db row set $db $row --cell 'Due={ \"start\":\"2026-12-24T10:00:00+01:00\",\"include_time\":true}'
```

When a value itself holds a quote or a `\`, build the JSON from an object:

```powershell
$json = @{ check = @('first task') } | ConvertTo-Json -Compress
appf db row set $db $row --cell ('Steps= ' + ($json -replace '(\\*)"', '$1$1\"'))
```

A plain cell value that holds a space and ends in `\` gets a `"` at its end. Read such a cell back.

## Read JSON

There is no `jq`. **Put parentheses around `appf ... | ConvertFrom-Json` before you filter a list.**
Without them, `Where-Object` gets the whole list as one object and lets every row through, and a
delete behind it would take them all.

```powershell
(appf --json db rows $db | ConvertFrom-Json) |
  Where-Object { $_.cells.Title -match 'login' } |
  ForEach-Object { "$($_.id)  $($_.cells.Title)" }
```

Find pages by name:

```powershell
function Find-Page($nodes, $pattern) {
  foreach ($node in $nodes) {
    if ($node.name -match $pattern) { "$($node.view_id)  $($node.name)" }
    if ($node.children) { Find-Page $node.children $pattern }
  }
}
Find-Page (appf --json tree | ConvertFrom-Json) 'meeting'
```

## Stop at a failure

`&&` does not exist. Check `$LASTEXITCODE` after each command whose result the next one needs.

## Replace all the content of a page

Read the section with this name in [write.md](write.md) first: the same conditions hold. This
function takes the place of the Bash commands there. Paste it into the session. Windows refuses to
run script files by default, and a function needs no change to that setting.

```powershell
function Replace-Page($page, $new) {
  $ErrorActionPreference = 'Stop'
  $keep = Join-Path $env:TEMP "appf-$([guid]::NewGuid())"
  New-Item -ItemType Directory $keep | Out-Null
  "copy of the old page: $keep"
  appf doc get $page | Set-Content -Encoding UTF8 "$keep\before.md"
  if ($LASTEXITCODE) { throw 'doc get failed' }
  $json = appf --json doc blocks $page
  if ($LASTEXITCODE) { throw 'doc blocks failed' }
  $old = @(($json | ConvertFrom-Json).blocks | ForEach-Object { $_.id })
  appf doc append $page --file $new
  if ($LASTEXITCODE) { throw 'doc append failed: read the page' }
  if ($old) { appf doc rm-block $page -- $old }
  if ($LASTEXITCODE) { throw 'doc rm-block failed: read the page' }
}
Replace-Page "General/Notes/Meeting" new.md
```
