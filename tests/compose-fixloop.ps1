param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Output,
    [int]$Port = 9331,
    [switch]$Before,
    [string[]]$Finding = @('1','2','3','4','5','6','7','8','12','14')
)

$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$Output = [IO.Path]::GetFullPath($Output)
New-Item -ItemType Directory -Force -Path $Output | Out-Null
$suffix = if ($Before) { 'before' } else { 'after' }
$scenarios = @{
    '1' = 'forward_from_list_waits_for_original_and_can_retry'
    '2' = 'send_and_schedule_validate_the_active_from'
    '3' = 'send_shows_subject_placeholder_and_attachment_warnings'
    '4' = 'unsupported_draft_opens_an_editable_copy'
    '5' = 'edit_as_new_keeps_readable_body_and_files'
    '6' = 'recipient_error_keeps_focus_after_autosave'
    '7' = 'undo_send_restores_receipt_and_delivery_notification'
    '8' = 'demo_accepts_a_scheduled_reply'
    '12' = 'late_signatures_and_from_changes_keep_the_written_body'
    '14' = 'ctrl_z_undoes_the_template_subject_and_body'
    'r1' = 'template_undo_leaves_recipients_after_a_writer_edit'
    'r2' = 'late_forward_keeps_the_new_composer_and_focus'
    'r4' = 'resend_after_undo_warns_about_the_missing_file'
    'r5' = 'truncated_reader_body_cannot_be_forwarded'
    'r6' = 'body_undo_works_after_switching_signatures'
    'r8' = 'warning_details_wrap_and_scroll_at_minimum_width'
    'r11' = 'malformed_recipient_has_inline_error_and_focus'
    'r12' = 'retry_accepts_a_fresh_enter_as_soon_as_visible'
    'r13' = 'body_list_media_survives_the_forward_send'
    'r14' = 'template_redo_preserves_the_writers_reentered_recipient'
    'r15' = 'editable_draft_copy_sends_new_bold_text'
    'r18' = 'warning_track_and_thumb_scroll_before_approval'
    'r19' = 'template_replay_keeps_blind_recipient_blind'
    'r20' = 'plain_forward_keeps_every_source_file'
    'r21' = 'html_media_forward_has_readable_plain_text'
    'r24' = 'repeated_template_shows_one_chip_per_field'
    'r26' = 'deleted_forward_quote_does_not_send_the_hidden_chart'
    'r26-plain' = 'intact_plain_forward_shows_its_inline_image_as_a_file'
    'r27' = 'template_undo_keeps_body_and_envelope_together_past_32_steps'
    'r29' = 'forwarded_image_description_does_not_trigger_placeholder_warning'
    'r30' = 'reopened_image_draft_shows_and_sends_its_plain_attachment'
    'r30-forward' = 'rich_forward_draft_reopens_and_sends_plain_with_named_files'
    'r31' = 'plain_quote_keeps_the_other_image_after_delete_and_undo'
    'r31-reply' = 'expanded_plain_reply_keeps_the_other_image_after_delete_and_undo'
    'r32' = 'saved_plain_forward_keeps_imported_and_authored_text_distinct'
    'r33' = 'authored_block_quote_warns_before_send'
    'r34' = 'plain_forward_prefix_trim_keeps_both_named_photos'
    'r34-reply' = 'plain_reply_prefix_trim_keeps_both_named_photos'
    'r35' = 'plain_editable_table_copy_keeps_pdf_and_photos'
    'r36' = 'untouched_rich_forward_sends_the_saved_mime_alternatives'
    'r36-plain' = 'untouched_forward_reopened_plain_sends_its_saved_text'
    'r37' = 'caption_correction_and_attachment_undo_are_independent'
}

function Command([string]$Line) {
    $writer.WriteLine($Line)
    $reply = $reader.ReadLine()
    if (!$reply -or $reply -match '^(error|usage|unknown key)') { throw "$Line returned $reply" }
    $reply
}

function Step([string]$Line) { Command $Line | Out-Null }
function State { Command 'composer state' | ConvertFrom-Json }
function Shot([string]$Name = $(if ($id.StartsWith('r')) { "pr67-$($id.Substring(1))-$suffix" } else { "comp-$id-$suffix" })) {
    Step "screenshot $(Join-Path $Output "$Name.png")"
}

function Check([bool]$Condition, [string]$Message) {
    if (!$Condition) { throw $Message }
}

function Ready {
    Start-Sleep -Milliseconds 350
    $state = Command 'shell' | ConvertFrom-Json
    Check ($state.background -and !$state.focused) 'The demo must stay in the background'
    Check ($state.scale -eq 1) 'Screenshots require a scale of 1'
}

function SelectFirstMessage {
    foreach ($attempt in 1..20) {
        $shell = Command 'shell' | ConvertFrom-Json
        if ($shell.list_rows -gt 0) { Step 'select 0'; return }
        Start-Sleep -Milliseconds 200
    }
    throw 'The demo did not load the message list'
}

function WaitForwardRetry {
    foreach ($attempt in 1..60) {
        $dialog = Command 'drag-state' | ConvertFrom-Json
        if ($dialog.ask_ready -and $dialog.ask -match 'RetryForward') { return }
        Start-Sleep -Milliseconds 40
    }
    throw 'Retry dialog never became ready'
}

function WaitForwardComposer {
    foreach ($attempt in 1..60) {
        if ((State).title -eq 'Forward') { return }
        Start-Sleep -Milliseconds 40
    }
    throw 'The forward composer did not open'
}

function ComposeMessage([string]$Subject = 'Sender check') {
    Step 'composer new Ada <ada.fernwood@example.com>'
    Step "composer set subject $Subject"
    Step 'composer set body Meeting confirmed.'
    Ready
}

function OpenWarningStressFixture {
    $file = ('approved-financial-' * 15) + 'ENDING.xlsx'
    $fields = (1..24 | ForEach-Object { '{{' + ('detailed_approval_field_' * 3) + $_ + '}}' }) -join ', '
    Step "composer missing $file"
    Step "composer set body Attached $fields, {{final_approval}}."
    Step 'composer send'
    Ready
    $warning = Command 'composer warn state' | ConvertFrom-Json
    Check ($warning.kind -eq 'Missing' -and $warning.msg -match 'ENDING.xlsx') 'Expected the complete missing-file detail'
    Step 'composer warn send'
    Check ((State).warn -eq 'Subject') 'Missing-file approval skipped the subject warning'
    Step 'composer warn send'
    Ready
    $warning = Command 'composer warn state' | ConvertFrom-Json
    Check ($warning.kind -eq 'Placeholder' -and $warning.msg -match 'final_approval' -and $warning.scroll_max -gt 0) 'Expected the scrollable placeholder detail'
    $warning
}

function FromEdit([string]$Address) {
    Step 'click 1245 106'
    Step 'key Ctrl+a'
    Step "type $Address"
}

function SelectBody([string]$Needle, [switch]$AtStart) {
    $body = (State).body
    $at = $body.IndexOf($Needle, [StringComparison]::Ordinal)
    Check ($at -ge 0) "No body text matches $Needle"
    $start = [Text.Encoding]::UTF8.GetByteCount($body.Substring(0, $at))
    $end = if ($AtStart) { $start } else { $start + [Text.Encoding]::UTF8.GetByteCount($Needle) }
    Step "composer select-body $start $end"
}

function OpenFixture([string]$Json, [string]$Id) {
    $fixture = Join-Path $runtime 'message.json'
    $Json | Set-Content -LiteralPath $fixture -Encoding utf8NoBOM
    Step "reader-pref thread-from $fixture"
    Step "open $Id"
    Ready
}

foreach ($id in $Finding) {
    $runtime = Join-Path $Output "runtime-$suffix-$id-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $runtime | Out-Null
    $env:MDMAIL_AUTOMATION = '1'
    $env:MDMAIL_DEMO = '1'
    $env:MDMAIL_PROFILE = "compose-review-$suffix-$id-$Port"
    $env:MDMAIL_AUTOMATION_PORT = [string]$Port
    $env:MDMAIL_SHOTS_DIR = $Output
    $env:MDMAIL_DEMO_LATENCY_MS = if ($id -in @('1','r2','r12')) { '1200' } else { '0' }
    $env:APPDATA = $runtime
    $env:LOCALAPPDATA = $runtime
    $env:TEMP = $runtime
    $env:TMP = $runtime
    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $runtime 'webview'
    Check (!(Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue)) "Port $Port is in use"
    $process = Start-Process -FilePath $Exe -WindowStyle Hidden -PassThru -WorkingDirectory $runtime
    $socket = $null
    try {
        $listening = $false
        foreach ($attempt in 1..100) {
            if ($process.HasExited) { throw 'The demo exited before opening its automation port' }
            $listener = Get-NetTCPConnection -State Listen -LocalPort $Port -ErrorAction SilentlyContinue
            if ($listener) {
                Check ($listener.OwningProcess -eq $process.Id) "Unexpected owner of port $Port"
                $listening = $true
                break
            }
            Start-Sleep -Milliseconds 100
        }
        Check $listening 'The demo automation port did not open'
        $socket = [Net.Sockets.TcpClient]::new('127.0.0.1', $Port)
        $socket.ReceiveTimeout = 15000
        $stream = $socket.GetStream()
        $reader = [IO.StreamReader]::new($stream)
        $writer = [IO.StreamWriter]::new($stream)
        $writer.NewLine = "`n"
        $writer.AutoFlush = $true
        Step 'resize 1280 800'
        Step 'theme light'
        Ready

        switch ($id) {
            { $_ -match '^r3[4-7]($|-)' } {
                if ($id -notmatch '^r36') { Step 'composer pref plainTextMode on' }
                $source = '[{"id":"a0-inbox-m3","subject":"Thursday briefing","from":[{"email":"robin@example.org"}],"to":[{"email":"pat@example.org"}],"cc":[{"email":"team@example.org"}],"bcc":[{"email":"blind@example.org"}],"htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":"<p>Original {{source_code}}.</p><img src=\"cid:map@test\" alt=\"Map\"><img src=\"cid:plan@test\" alt=\"Plan\"><p>End of brief.</p>"}},"attachments":[{"cid":"map@test","blobId":"map","name":"client-map.png","type":"image/png","size":430},{"cid":"plan@test","blobId":"plan","name":"team-plan.png","type":"image/png","size":550},{"blobId":"agenda","name":"agenda.pdf","type":"application/pdf","size":330}]}]' | ConvertFrom-Json
                $expected = @('agenda.pdf','client-map.png','team-plan.png')
                $expectedText = $null
                $expectedHtml = $null
                if ($id -eq 'r35') {
                    $source.id = 'a0-drafts-m0'
                    $source | Add-Member -NotePropertyName keywords -NotePropertyValue @{'$draft'=$true}
                    $source.bodyValues.h.value = '<table><tr><td>Thursday briefing</td></tr></table>' + $source.bodyValues.h.value
                    Step 'click 108 193'
                    Ready
                    OpenFixture (ConvertTo-Json -InputObject @($source) -Depth 15 -Compress) 'a0-drafts-m0'
                    Step 'key Tab'
                    Step 'key Enter'
                    Ready
                    Check ((State).title -eq 'Editable draft copy') 'The table draft did not open as an editable copy'
                } else {
                    if ($id -match '^r36') {
                        $source | Add-Member -NotePropertyName textBody -NotePropertyValue @(@{partId='t';type='text/plain'})
                        $source.bodyValues | Add-Member -NotePropertyName t -NotePropertyValue @{value="Original {{source_code}}.`nTelephone fallback: 020 7946 0123."}
                    }
                    OpenFixture (ConvertTo-Json -InputObject @($source) -Depth 15 -Compress) 'a0-inbox-m3'
                    if ($id -eq 'r34-reply') {
                        Step 'tool reply'
                        Ready
                        Step 'composer quote'
                        $expected = @('client-map.png','team-plan.png')
                    } else {
                        Step 'tool forward'
                        WaitForwardComposer
                    }
                    Step 'composer set to pat@example.org'
                    Step 'composer set cc team@example.org'
                    Step 'composer set bcc blind@example.org'
                    if ($id -match '^r34') {
                        SelectBody '[Map]' -AtStart
                        Step 'key Ctrl+Shift+Home'
                        Step 'key Delete'
                    } elseif ($id -match '^r36') {
                        $draft = Command 'composer draft-wire' | ConvertFrom-Json
                        $alternative = $draft.bodyStructure.subParts[0].subParts
                        $related = $alternative[1].subParts
                        $draft | Add-Member -NotePropertyName id -NotePropertyValue 'a0-drafts-m0'
                        $draft | Add-Member -NotePropertyName textBody -NotePropertyValue @($alternative[0])
                        $draft | Add-Member -NotePropertyName htmlBody -NotePropertyValue @($related[0])
                        $draft | Add-Member -NotePropertyName attachments -NotePropertyValue @(@($related | Select-Object -Skip 1) + @($draft.bodyStructure.subParts | Select-Object -Skip 1))
                        $expectedText = $draft.bodyValues.t.value
                        Check ($expectedText -match '020 7946 0123') 'The saved text alternative lacks its original fallback'
                        if ($id -eq 'r36') { $expectedHtml = $draft.bodyValues.h.value -creplace '<!--/?bb-[^>]*-->', '' }
                        Step 'composer close'
                        Ready
                        if ($id -eq 'r36-plain') { Step 'composer pref plainTextMode on' }
                        Step 'click 108 193'
                        Ready
                        OpenFixture (ConvertTo-Json -InputObject @($draft) -Depth 20 -Compress) 'a0-drafts-m0'
                        Check ((State).title -eq 'Draft') 'The saved forward did not reopen'
                    } else {
                        $body = (State).body
                        $start = [Text.Encoding]::UTF8.GetByteCount($body.Substring(0, $body.IndexOf('[Map]') + 1))
                        Step "composer select-body $start $($start + 1)"
                        Step 'type m'
                        Ready
                        Check ((State).body -cmatch '\[map\]') 'The caption correction did not land'
                    }
                }
                Ready
                if ($id -ne 'r36') {
                    Check ((((State).attachments | Sort-Object) -join ',') -ceq (($expected | Sort-Object) -join ',')) 'The tray has the wrong files'
                }
                Shot
                if ($id -eq 'r37') {
                    $row = [array]::IndexOf((State).attachments, 'client-map.png')
                    Step "composer remove-file $row"
                    Check ((State).attachments -notcontains 'client-map.png') 'The attachment close button did not remove the file'
                    Step 'composer blur'
                    Step 'key Ctrl+z'
                    Ready
                    Check ((State).attachments -contains 'client-map.png' -and (State).body -cmatch '\[map\]') 'Undo should restore the file and preserve the caption edit'
                    Shot 'pr67-37-undo-after'
                }
                Step 'composer send'
                Ready
                Check (!(State).open) 'Send did not reach the demo outbox on the first attempt'
                $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                Check ($entry.to -eq 'pat@example.org' -and $entry.cc -eq 'team@example.org' -and $entry.bcc -eq 'blind@example.org') 'The accepted envelope changed'
                Check ((($entry.attachments | Sort-Object) -join ',') -ceq (($expected | Sort-Object) -join ',')) 'The accepted filenames changed'
                if ($id -eq 'r36') {
                    Check ($entry.text -ceq $expectedText -and $entry.html -ceq $expectedHtml) 'The accepted MIME alternatives changed on reopen'
                } else {
                    Check (!$entry.html) 'The accepted plain message included HTML'
                    if ($id -eq 'r36-plain') { Check ($entry.text -ceq $expectedText) 'Reopening in plain mode changed the saved text part' }
                    elseif ($id -match '^r34') { Check ($entry.text.StartsWith('[Map]') -and $entry.text -match 'End of brief') 'The accepted text did not match the trimmed body' }
                    else { Check ($entry.text -match '\[Map\]' -and $entry.text -match 'End of brief') 'The accepted text lost the caption or the ending' }
                }
                if ($id -match '^r36') { Shot "pr67-$($id.Substring(1))-sent-after" }
            }
            'r30' {
                Step 'composer pref plainTextMode on'
                Step 'click 108 193'
                Ready
                OpenFixture '[{"id":"a0-drafts-m0","keywords":{"$draft":true},"subject":"Saved image draft","to":[{"email":"pat@example.org"}],"htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":"<p>Here is the draft image.</p><img src=\"cid:photo@test\" alt=\"Photo\"><p>Thanks, Robin</p>"}},"attachments":[{"partId":"photo","cid":"photo@test","blobId":"photo","name":"photo.png","type":"image/png","size":512}]}]' 'a0-drafts-m0'
                Check ((State).title -eq 'Draft' -and (State).attachments -contains 'photo.png') 'The reopened draft must show its named attachment'
                Shot
                Step 'composer send'
                $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                Check ($entry.to -eq 'pat@example.org' -and $entry.text -match 'Here is the draft image\.' -and $entry.text -match 'Thanks, Robin' -and !$entry.html -and $entry.attachments.Count -eq 1 -and $entry.attachments[0] -eq 'photo.png') 'The accepted draft must be plain and include the visible file'
            }
            { $_ -in 'r30-forward','r31','r31-reply','r32' } {
                if ($id -ne 'r30-forward') { Step 'composer pref plainTextMode on' }
                OpenFixture '[{"id":"a0-inbox-m3","subject":"Project brief","from":[{"email":"robin@example.com"}],"htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":"<p>Original: {{project_code}}</p><img src=\"cid:map@test\" alt=\"Map\"><img src=\"cid:plan@test\" alt=\"Timeline\"><p>End of brief.</p>"}},"attachments":[{"partId":"map","cid":"map@test","blobId":"map","name":"map.png","type":"image/png","size":430},{"partId":"plan","cid":"plan@test","blobId":"timeline","name":"private-plan.png","type":"image/png","size":550},{"partId":"agenda","blobId":"agenda","name":"agenda.pdf","type":"application/pdf","size":330}]}]' 'a0-inbox-m3'
                if ($id -eq 'r31-reply') {
                    Step 'tool reply'
                    Ready
                    Step 'composer quote'
                } else {
                    Step 'tool forward'
                    WaitForwardComposer
                }
                Step 'composer set to pat@example.org'
                Ready
                if ($id -in 'r30-forward','r32') {
                    $draft = Command 'composer draft-wire' | ConvertFrom-Json
                    Check ([bool]$draft.'header:X-Mdmail-Draft-Text-Origin:asText') 'The draft wire must persist text origins'
                    $body = $draft.bodyStructure.subParts[0]
                    $files = @($draft.bodyStructure.subParts | Select-Object -Skip 1)
                    if ($id -eq 'r30-forward') {
                        Check ($body.type -eq 'multipart/alternative') 'The initial forward must save as HTML'
                        $parts = $body.subParts[1].subParts
                        $draft | Add-Member -NotePropertyName htmlBody -NotePropertyValue @($parts[0])
                        $files += @($parts | Select-Object -Skip 1)
                        $body = $body.subParts[0]
                    }
                    $draft | Add-Member -NotePropertyName id -NotePropertyValue 'a0-drafts-m0'
                    $draft | Add-Member -NotePropertyName textBody -NotePropertyValue @($body)
                    $draft | Add-Member -NotePropertyName attachments -NotePropertyValue $files
                    Step 'composer close'
                    Ready
                    Step 'composer pref plainTextMode on'
                    Step 'click 108 193'
                    Ready
                    OpenFixture (ConvertTo-Json -InputObject @($draft) -Depth 20 -Compress) 'a0-drafts-m0'
                    Check ((State).title -eq 'Draft' -and (State).attachments.Count -eq 3) 'The saved forward must reopen with all named attachments'
                    if ($id -eq 'r32') {
                        SelectBody 'Original:'
                        Step 'type See: Original:'
                        Ready
                        Shot 'pr67-32-reopened-after'
                    } else { Shot }
                    Step 'composer send'
                    Ready
                    Check (!(State).open) 'Source placeholders and the captions must not trigger a warning'
                    if ($id -eq 'r32') { Shot }
                } else {
                    SelectBody 'Original:'
                    Step 'type See: Original:'
                    Ready
                    Check ((State).attachments -contains 'map.png' -and (State).attachments -contains 'private-plan.png') 'Typing next to the source lost an image node'
                    SelectBody '[Map]'
                    Step 'key Delete'
                    Ready
                    Check ((State).attachments -contains 'map.png' -and (State).attachments -contains 'private-plan.png') 'Deleting text must keep both files'
                    Shot
                    Step 'key Ctrl+z'
                    Ready
                    Check ((State).attachments -contains 'map.png' -and (State).attachments -contains 'private-plan.png') 'Undo did not restore the selected image'
                    Shot "pr67-$($id.Substring(1))-undo-after"
                    SelectBody '[Map]'
                    Step 'key Delete'
                    Step 'composer send'
                }
                $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                $original = if ($id -eq 'r30-forward') { 'Original:' } else { 'See: Original:' }
                Check ($entry.to -eq 'pat@example.org' -and $entry.text -match "$original \{\{project_code\}\}" -and $entry.text -match '\[Timeline\]' -and $entry.text -match 'End of brief' -and !$entry.html -and $entry.attachments -contains 'private-plan.png') 'The accepted message lost text, recipient, or its surviving image'
                Check (($entry.attachments -contains 'map.png') -and ($entry.attachments -contains 'agenda.pdf') -eq ($id -ne 'r31-reply')) 'The accepted filenames differ from the tray'
            }
            'r33' {
                Step 'composer new pat@example.org'
                Step 'composer set subject Proposed announcement'
                Step 'composer blur'
                Step 'key Ctrl+Shift+q'
                Step 'type The offer is valid until {{deadline}}.'
                Ready
                Step 'composer send'
                Ready
                Check ((State).warn -eq 'Placeholder' -and (Command 'composer warn state') -match '\{\{deadline\}\}') 'The authored quote did not show its unresolved placeholder'
                Shot
                Step 'composer warn send'
                $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                Check ($entry.to -eq 'pat@example.org' -and $entry.text -match '> The offer is valid until \{\{deadline\}\}' -and $entry.html -match '<blockquote[^>]*>.*\{\{deadline\}\}' -and !$entry.attachments.Count) 'The approved message must retain the quoted wording and no attachments'
            }
            { $_ -in 'r26','r26-plain','r29' } {
                if ($id -eq 'r26-plain') { Step 'composer pref plainTextMode on' }
                $fixture = Join-Path $runtime 'forward-source.json'
                '[{"id":"a0-inbox-m3","subject":"Source diagram","from":[{"email":"robin@example.com"}],"htmlBody":[{"partId":"h","type":"text/html"}],"bodyValues":{"h":{"value":"<p>Read the original.</p><img src=\"cid:figure@demo\" alt=\"Diagram\">"}},"attachments":[{"partId":"file","blobId":"chart","name":"payroll-chart.png","cid":"figure@demo","type":"image/png","size":1200}]}]' |
                    Set-Content -LiteralPath $fixture -Encoding utf8NoBOM
                Step "reader-pref thread-from $fixture"
                Step 'open a0-inbox-m3'
                Ready
                Step 'tool forward'
                WaitForwardComposer
                Step 'composer set to pat@example.org'
                if ($id -eq 'r26') {
                    Step 'composer blur'
                    Step 'key Ctrl+a'
                    Step 'key Backspace'
                    Step 'type Public meeting moved to Friday.'
                    Step 'composer set subject Public update'
                    Ready
                    Check (!(State).attachments.Count) 'The replaced composer should have an empty tray'
                    Shot
                    Step 'composer send'
                    $outbox = Command 'composer outbox' | ConvertFrom-Json
                    $entry = $outbox.accepted[-1]
                    Check ($entry.to -eq 'pat@example.org' -and $entry.text -eq 'Public meeting moved to Friday.' -and !$entry.html -and (($entry.attachments -contains 'payroll-chart.png') -eq $Before.IsPresent)) 'The accepted public update has the wrong envelope, body, or files'
                } elseif ($id -eq 'r26-plain') {
                    Ready
                    Check ((State).attachments.Count -eq 1 -and (State).attachments[0] -eq 'payroll-chart.png') 'The plain forward must show its only outgoing file before Send'
                    Shot 'pr67-26-intact-plain-after'
                    Step 'composer send'
                    $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                    Check ($entry.to -eq 'pat@example.org' -and $entry.text -match 'Read the original' -and !$entry.html -and $entry.attachments.Count -eq 1 -and $entry.attachments[0] -eq 'payroll-chart.png') 'The plain forward did not send exactly the file shown in the tray'
                } else {
                    Step 'composer send'
                    Ready
                    if ($Before) {
                        Check ((State).warn -eq 'Placeholder') 'The baseline should show the spurious placeholder warning'
                        Shot
                        Step 'composer warn send'
                    }
                    $outbox = Command 'composer outbox' | ConvertFrom-Json
                    $entry = $outbox.accepted[-1]
                    Check ($entry.to -eq 'pat@example.org' -and $entry.text -match '\[Diagram\]' -and $entry.html -match 'cid:figure@demo' -and $entry.attachments.Count -eq 1 -and $entry.attachments[0] -eq 'payroll-chart.png') 'The accepted forward changed its envelope, text, HTML, or inline file'
                    if (!$Before) { Shot }
                }
            }
            'r27' {
                Step 'click 110 253'
                Ready
                Step 'open a0-sent-m12'
                Ready
                Step 'tool more'
                Step 'menu-pick Save as template'
                Ready
                Step 'key Ctrl+a'
                Step 'type Long history template'
                Step 'click 848 470'
                Ready
                Step 'composer new'
                for ($n = 0; $n -lt 33; $n++) {
                    Step 'composer templates'
                    Start-Sleep -Milliseconds 120
                    Step 'click 488 298'
                    Start-Sleep -Milliseconds 120
                }
                Check ((State).to -match 'ada@' -and (State).subject -eq 'Room booking') 'The template fixture was not inserted'
                Step 'composer blur'
                for ($n = 0; $n -lt 33; $n++) { Step 'key Ctrl+z' }
                Ready
                $draft = State
                Check (!$draft.body.Trim() -and (($draft.to -match 'ada@') -eq $Before.IsPresent) -and ([bool]$draft.subject -eq $Before.IsPresent)) 'The oldest template body and envelope did not undo together'
                Step 'composer set body Only the replacement text.'
                Ready
                Shot
                if (!$Before) { Step 'composer set to pat@example.org'; Step 'composer set subject Replacement' }
                Step 'composer send'
                $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                $to = if ($Before) { 'ada@' } else { '^pat@example.org$' }
                Check ($entry.to -match $to -and !$entry.cc -and !$entry.bcc -and $entry.text -eq 'Only the replacement text.' -and !$entry.html -and !$entry.attachments.Count) 'The accepted replacement has the wrong message data'
            }
            { $_ -in 'r19','r24' } {
                Step 'click 110 253'
                Ready
                Step 'open a0-sent-m12'
                Ready
                Step 'tool more'
                Step 'menu-pick Save as template'
                Ready
                Step 'key Ctrl+a'
                Step 'type Recipient template'
                Step 'click 848 470'
                Ready
                Step 'composer new'
                Step 'composer templates'
                Ready
                Step 'click 488 298'
                Ready
                $ada = (State).to
                Check ($ada -match 'ada@') 'Ada was not inserted by the template'
                if ($id -eq 'r19') {
                    Step 'composer blur'
                    Step 'key Ctrl+z'
                    Step "composer set to $ada"
                    Step 'composer blur'
                    Step 'key Ctrl+y'
                    Step 'composer set to pat@example.org'
                    Step 'composer set cc copy@example.org'
                    Step "composer set bcc $ada, private@example.org"
                    Step 'composer blur'
                    Step 'key Ctrl+z'
                    Step 'key Ctrl+y'
                    Ready
                    Check ((((State).to -match 'ada@') -eq $Before.IsPresent) -and (State).bcc -match 'ada@') 'The visible and blind recipient fields do not match the expected replay behavior'
                } else {
                    Step 'composer templates'
                    Ready
                    Step 'click 488 298'
                    Ready
                    $duplicates = [regex]::Matches((State).to, 'ada@').Count
                    Check ($duplicates -eq $(if ($Before) { 2 } else { 1 })) 'Unexpected number of chips after two insertions'
                }
                Shot
                Step 'composer attachdemo review.pdf 2'
                $expected = Command 'composer outgoing' | ConvertFrom-Json
                Step 'composer send'
                $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                Check ($entry.text -eq $expected.text -and $entry.html -eq $expected.html -and $entry.attachments -contains 'review.pdf') 'The outbox received the wrong text, HTML, or file'
                if ($id -eq 'r19') {
                    Check (($entry.to -match 'ada@') -eq $Before.IsPresent -and $entry.to -match 'pat@example.org' -and $entry.cc -eq 'copy@example.org' -and $entry.bcc -match 'ada@' -and $entry.bcc -match 'private@example.org') 'Template replay changed the accepted envelope'
                } else {
                    Check ([regex]::Matches($entry.to, 'ada@').Count -eq 1) 'The accepted envelope should contain one Ada'
                }
            }
            { $_ -in 'r20','r21' } {
                if ($id -eq 'r20') { Step 'composer pref plainTextMode on' }
                $fixture = Join-Path $runtime 'mixed-media.json'
                '[{"id":"a0-inbox-m3","subject":"Review media","from":[{"email":"robin@example.com"}],"textBody":[{"partId":"h","type":"text/html"},{"partId":"front","type":"image/png","cid":"front@photo","blobId":"front","name":"front.png"}],"htmlBody":[{"partId":"h","type":"text/html"},{"partId":"front","type":"image/png","cid":"front@photo","blobId":"front","name":"front.png"}],"bodyValues":{"h":{"value":"<p>First paragraph.</p><img src=\"cid:front@photo\"><p>Final instruction.</p>"}},"attachments":[{"partId":"back","blobId":"back","type":"image/png","name":"back.png"},{"partId":"loose","blobId":"loose","type":"image/png","name":"loose.png"}]}]' |
                    Set-Content -LiteralPath $fixture -Encoding utf8NoBOM
                Step "reader-pref thread-from $fixture"
                Step 'open a0-inbox-m3'
                Ready
                Step 'tool forward'
                WaitForwardComposer
                Step 'composer set to pat@example.org'
                Step 'composer set cc copy@example.org'
                Step 'composer set bcc blind@example.org'
                Ready
                Shot
                Step 'composer send'
                $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                Check ($entry.to -eq 'pat@example.org' -and $entry.cc -eq 'copy@example.org' -and $entry.bcc -eq 'blind@example.org') 'The accepted envelope changed'
                Check ($entry.text -match 'First paragraph' -and $entry.text -match 'Final instruction' -and ($entry.text -match '<p>') -eq $Before.IsPresent) 'The accepted plain text does not match the expected conversion'
                Check ($entry.attachments -contains 'back.png' -and $entry.attachments -contains 'loose.png') 'The outbox lost an ordinary file'
                if ($id -eq 'r20') {
                    Check (!$entry.html -and ($entry.attachments -contains 'front.png') -ne $Before.IsPresent) 'Plain Forward did not retain the referenced image exactly once'
                } else {
                    Check ($entry.html -match 'cid:front@photo' -and $entry.attachments.Count -eq 3) 'Rich Forward lost the HTML reference or files'
                }
            }
            'r13' {
                $fixture = Join-Path $runtime 'media-in-body.json'
                '[{"id":"a0-inbox-m3","subject":"Media between two sections","from":[{"email":"robin@example.com"}],"textBody":[{"partId":"first","type":"text/plain"},{"partId":"photo","type":"image/jpeg","name":"inline.jpg","blobId":"demo-photo","size":1200},{"partId":"last","type":"text/plain"}],"htmlBody":[{"partId":"first","type":"text/plain"},{"partId":"photo","type":"image/jpeg","name":"inline.jpg","blobId":"demo-photo","size":1200},{"partId":"last","type":"text/plain"}],"bodyValues":{"first":{"value":"First section is complete."},"last":{"value":"Final instruction: wait for approval."}}}]' |
                    Set-Content -LiteralPath $fixture -Encoding utf8NoBOM
                Step "reader-pref thread-from $fixture"
                Step 'open a0-inbox-m3'
                Ready
                Step 'tool forward'
                if ($Before) {
                    WaitForwardRetry
                    Check (!(State).open -and !(Command 'composer outbox' | ConvertFrom-Json).sent.Count) 'The baseline should refuse the forward'
                    Shot
                } else {
                    WaitForwardComposer
                    Step 'composer set to pat@example.org'
                    Ready
                    Shot
                    Step 'composer send'
                    $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                    Check ($entry.to -eq 'pat@example.org' -and $entry.text -match 'First section is complete' -and $entry.text -match 'Final instruction: wait for approval' -and $entry.attachments.Count -eq 1 -and $entry.attachments[0] -eq 'inline.jpg') 'The outbox lost the recipient, text, or image blob'
                }
            }
            'r14' {
                Step 'click 110 253'
                Ready
                Step 'open a0-sent-m12'
                Ready
                Step 'tool more'
                Step 'menu-pick Save as template'
                Ready
                Step 'key Ctrl+a'
                Step 'type Recipient template'
                Step 'click 848 470'
                Ready
                Step 'composer new'
                Step 'composer templates'
                Ready
                Step 'click 488 298'
                Ready
                $ada = (State).to
                Check ($ada -match 'ada@') 'The demo template did not insert Ada'
                Step 'composer blur'
                Step 'key Ctrl+z'
                Check (!(State).to) 'The first Undo did not remove the template recipient'
                Step "composer set to $ada, pat@example.org"
                Step 'composer blur'
                Step 'key Ctrl+y'
                Step 'key Ctrl+z'
                Ready
                Shot
                $to = (State).to
                Check (($to -match 'ada@') -ne $Before.IsPresent -and $to -match 'pat@example.org') 'The second Undo did not preserve the re-entered recipients'
                Step 'composer set subject Review for both'
                Step 'composer set body Please review the figures.'
                Step 'composer attachdemo figures.pdf 2'
                Step 'composer send'
                $outbox = Command 'composer outbox' | ConvertFrom-Json
                Check (($outbox.sent[-1] -match 'ada@') -ne $Before.IsPresent -and $outbox.sent[-1] -match 'pat@example.org') 'The outbox received the wrong recipients'
                if (!$Before) {
                    Check ($outbox.accepted[-1].text -eq 'Please review the figures.' -and $outbox.accepted[-1].attachments[0] -eq 'figures.pdf') 'The outbox received the wrong body or file'
                }
            }
            'r15' {
                Step 'click 108 194'
                Ready
                Step 'open 0'
                Ready
                Step 'key Tab'
                Step 'key Enter'
                Ready
                $copy = State
                Check ($copy.title -eq 'Editable draft copy' -and $copy.to -match '@' -and $copy.copy_notice) 'The draft copy did not open with recipients'
                Step 'composer set subject Agenda review'
                Step 'composer blur'
                Step 'key Ctrl+b'
                Step 'type Bold review'
                Step 'key Enter'
                Step 'composer attachdemo agenda.pdf 2'
                Ready
                Shot
                $body = Command 'composer outgoing' | ConvertFrom-Json
                Check ($body.text -match 'Bold review' -and (($body.html -match '<strong>Bold review</strong>') -ne $Before.IsPresent) -and ((State).rich_body -ne $Before.IsPresent)) 'The new copy has the wrong editor or outgoing formatting'
                Step 'composer send'
                $outbox = Command 'composer outbox' | ConvertFrom-Json
                Check ($outbox.sent.Count -eq 1) 'The editable copy did not reach the outbox'
                if (!$Before) {
                    Check ($outbox.accepted[-1].to -eq $copy.to -and $outbox.accepted[-1].html -match '<strong>Bold review</strong>' -and $outbox.accepted[-1].attachments -contains 'agenda.pdf') 'The outbox lost the recipients, formatting, or attachment'
                }
            }
            'r18' {
                Step 'resize 520 480'
                Step 'theme dark'
                ComposeMessage ''
                if (!$Before) {
                    $warning = OpenWarningStressFixture
                    Step 'composer warn send'
                    Check ((State).warn -eq 'Placeholder') 'Approval was enabled before the details were shown'
                    $track = $warning.scrollbar[0]
                    $thumb = $warning.scrollbar[1]
                    $x = [int]($track[0] + $track[2] / 2)
                    $page = [int]($track[1] + $track[3] - 3)
                    Step "click $x $page"
                    Ready
                    Check ((Command 'composer warn state' | ConvertFrom-Json).scroll -gt 0) 'The track click did not page'
                    Shot 'pr67-18-track-after'
                    Step 'key Home'
                    Ready
                    $start = [int]($thumb[1] + $thumb[3] / 2)
                    $bottom = [int]($track[1] + $track[3] + 12)
                    $outside = $x - 30
                    Step "down $x $start"
                    Step "hover $outside $bottom"
                    Step "up $outside $bottom"
                    Ready
                    Shot
                    $warning = Command 'composer warn state' | ConvertFrom-Json
                    Check ($warning.scroll -ge $warning.scroll_max - 0.5) 'Thumb drag never reached the end'
                    Step 'composer warn send'
                    Check ((State).warn -eq 'Attachment') 'Placeholder approval skipped the attachment warning'
                    Step 'composer warn send'
                    $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                    Check ($entry.to -match 'ada' -and $entry.text -match 'final_approval' -and !$entry.attachments.Count) 'The approved warning did not send the expected draft'
                    break
                }
                $file = ('approved-financial-' * 15) + 'ENDING.xlsx'
                Step "composer missing $file"
                Step 'composer set body Attached {{project_owner}}, {{billing_contact}}, {{contract_number}}, {{delivery_location}}, {{reviewer_name}}, {{purchase_order}}, {{final_approval}}.'
                Step 'composer send'
                Ready
                Check ((Command 'composer warn state' | ConvertFrom-Json).scroll_max -gt 0) 'The warning list did not overflow'
                Step 'composer warn send'
                Check ((State).warn -eq 'Combined') 'Approval was enabled before the full warning list was shown'
                Step 'click 473 349'
                Ready
                Check (((Command 'composer warn state' | ConvertFrom-Json).scroll -gt 0) -ne $Before.IsPresent) 'The track click did not have the expected effect'
                if (!$Before) { Shot 'pr67-18-track-after' }
                Step 'key Home'
                Ready
                Step 'down 473 190'
                Step 'hover 441 335'
                Step 'up 441 335'
                Ready
                Shot
                $warning = Command 'composer warn state' | ConvertFrom-Json
                Check (($warning.scroll -ge ($warning.scroll_max - 0.5)) -ne $Before.IsPresent) 'The warning thumb did not reach the end while dragged off the track'
                if (!$Before) {
                    Step 'composer warn send'
                    $entry = (Command 'composer outbox' | ConvertFrom-Json).accepted[-1]
                    Check ($entry.to -match 'ada' -and $entry.text -match 'final_approval' -and !$entry.attachments.Count) 'The approved warning did not send the expected draft'
                }
            }
            'r1' {
                Step 'click 110 253'
                Ready
                Step 'open a0-sent-m12'
                Ready
                Step 'tool more'
                Step 'menu-pick Save as template'
                Ready
                Step 'key Ctrl+a'
                Step 'type Recipient template'
                Step 'click 848 470'
                Ready
                Step 'composer new'
                Step 'composer templates'
                Ready
                Step 'click 488 298'
                Ready
                Check ((State).to -match 'ada@') 'Template recipient was not inserted'
                $to = (State).to
                Step "composer set to $to, pat@example.org"
                Step 'composer blur'
                Step 'key Ctrl+z'
                Ready
                Shot
                $state = State
                Check ($state.to -match 'ada@' -and $state.to -match 'pat@example.org') 'Undo changed recipients after the writer edited a field'
                Check (!$state.subject) 'Template undo left the template subject'
                Step 'composer set subject Message for Pat only'
                Step 'composer set body Hello Pat.'
                Step 'composer send'
                $outgoing = (Command 'composer outbox' | ConvertFrom-Json).sent[-1]
                Check ($outgoing -match 'ada@' -and $outgoing -match 'pat@example.org') 'The outgoing envelope differs from the committed recipients'
            }
            'r2' {
                Step 'pane off'
                SelectFirstMessage
                Step 'select a0-inbox-m3'
                Step 'key f'
                Step 'composer new'
                Step 'composer set subject Separate message to Pat'
                Step 'composer type body Message for Pat only.'
                Start-Sleep -Milliseconds 1550
                Shot
                $state = State
                Check (($state.title -eq 'Forward') -eq $Before.IsPresent) 'The pending forward replaced the separate compose'
                if (!$Before) {
                    Check ($state.subject -eq 'Separate message to Pat' -and $state.body -match 'Message for Pat only' -and $state.focus -match 'Body' -and !$state.attachments.Count) 'The separate draft or focus changed during the forward fetch'
                }
            }
            'r4' {
                ComposeMessage 'Budget update'
                if ($Before) { Step 'composer missing budget.xlsx could not be copied.' }
                else { Step 'composer fixture-missing-file budget.xlsx' }
                Step 'composer send'
                Check ((State).warn -eq 'Missing') 'The first send must warn'
                Step 'composer warn send'
                Step 'composer undo'
                Step 'composer set body Revised budget update.'
                Step 'composer send'
                Ready
                Shot
                Check (((State).warn -eq 'Missing') -ne $Before.IsPresent) 'Undo Send lost the missing-file warning'
                if (!$Before) {
                    Step 'composer warn back'
                    Step 'composer attachdemo budget.xlsx 1'
                    Step 'composer send'
                    Check (!(State).open) 'The restored marker did not clear when the missing file was attached'
                }
            }
            'r5' {
                $message = Join-Path $runtime 'partial-message.json'
                '{"subject":"Partial message","htmlBody":[{"partId":"h","type":"text/html"}],"textBody":[{"partId":"t","type":"text/plain"}],"bodyValues":{"h":{"value":"<p>First half</p>","isTruncated":true},"t":{"value":"First half","isTruncated":true}}}' |
                    Set-Content -LiteralPath $message -Encoding utf8
                Step "reader-pref body-from $message"
                Step 'open 0'
                Ready
                Step 'tool forward'
                Ready
                Check ((State).open -eq $Before.IsPresent) 'A truncated reader body opened in a forward'
                if (!$Before) { Shot }
            }
            'r6' {
                ComposeMessage 'Signature history'
                Step 'composer fixture-signatures'
                Step 'composer type body Authored paragraph.\n'
                Step 'composer from-pick 1'
                Step 'composer blur'
                Step 'key Ctrl+z'
                Ready
                Shot
                $body = (State).body
                Check (($body -match 'Authored paragraph') -eq $Before.IsPresent -and $body -match 'Work sign-off') 'Identity change erased history or Undo brought back the old signature'
            }
            'r8' {
                Step 'resize 520 480'
                Step 'theme dark'
                ComposeMessage ''
                if (!$Before) {
                    $null = OpenWarningStressFixture
                    Shot
                    Step 'composer warn send'
                    Check ((State).warn -eq 'Placeholder') 'Send anyway accepted details that had not been shown'
                    Step 'key PageDown'
                    Ready
                    $warning = Command 'composer warn state' | ConvertFrom-Json
                    Check ($warning.scroll -gt 0 -and $warning.msg -match 'final_approval') 'The full placeholder detail must remain keyboard scrollable'
                    Shot 'pr67-8-scrolled-after'
                    break
                }
                $file = ('approved-financial-' * 15) + 'ENDING.xlsx'
                Step "composer missing $file"
                Step ('composer set body Attached {{project_owner}}, {{billing_contact}}, {{contract_number}}, {{delivery_location}}, {{reviewer_name}}, {{purchase_order}}, {{final_approval}}.')
                Step 'composer send'
                Ready
                $warning = Command 'composer warn state' | ConvertFrom-Json
                Shot
                Check (($warning.scroll_max -gt 0) -ne $Before.IsPresent) 'Long warnings have no scrollable viewport'
                if (!$Before) {
                    Step 'composer warn send'
                    Check ((State).warn -eq 'Combined') 'Send anyway accepted warnings that had not yet been shown'
                    Step 'key PageDown'
                    Ready
                    $scrolled = Command 'composer warn state' | ConvertFrom-Json
                    Check ($scrolled.scroll -gt 0 -and $scrolled.msg -match 'ENDING.xlsx' -and $scrolled.msg -match 'final_approval') 'The full warnings must remain readable and keyboard scrollable'
                    Shot 'pr67-8-scrolled-after'
                }
            }
            'r11' {
                Step 'resize 520 480'
                Step 'composer new'
                Step 'composer type to broken-address'
                Step 'composer set subject Please confirm'
                Step 'composer set body Hello.'
                Step 'composer blur'
                Step 'composer send'
                Ready
                Shot
                $state = State
                Check (($state.focus -match 'Field\(To\)' -and $state.recipient_error -match 'broken-address') -ne $Before.IsPresent) 'Invalid To has no field-level reason or focus'
            }
            'r12' {
                Step 'pane off'
                SelectFirstMessage
                Step 'select a0-inbox-m3'
                Step 'composer fail-forward'
                Step 'key f'
                if ($Before) { Start-Sleep -Milliseconds 1370 } else { WaitForwardRetry }
                Step 'key Enter'
                if ($Before) { Start-Sleep -Milliseconds 1450 } else { WaitForwardComposer }
                Check ((State).open -ne $Before.IsPresent) 'A fresh Enter did not restart the fetch promptly'
            }
            '1' {
                Step 'pane off'
                SelectFirstMessage
                Step 'select a0-inbox-m3'
                if (!$Before) { Step 'composer fail-forward' }
                Step 'key f'
                if (!$Before) {
                    Step 'composer send'
                    Check (!(State).open -and !(Command 'composer outbox' | ConvertFrom-Json).sent.Count) 'The forward could send before the original arrived'
                    WaitForwardRetry
                    Shot 'comp-1-retry-after'
                    Step 'key Enter'
                }
                if ($Before) { Start-Sleep -Milliseconds 1400 } else { WaitForwardComposer }
                $forward = Command 'composer outgoing' | ConvertFrom-Json
                Shot
                Check ($forward.text.Contains('the picture of the lake house') -ne $Before.IsPresent) 'Forward body did not match the expected version'
            }
            '2' {
                ComposeMessage
                FromEdit 'work-alias@example.org'
                Step 'composer send'
                Step 'composer undo'
                Ready
                Shot
                $visible = (State).from_override -contains 'work-alias@example.org'
                Check ($visible -ne $Before.IsPresent) 'Undo did not show the expected From address'
                if (!$Before) {
                    FromEdit 'invalid-sender'
                    Step 'composer schedule 0'
                    Ready
                    Check ((State).from_error -and (State).focus -match 'OverAddr') 'Schedule must keep and focus the invalid From'
                    Shot 'comp-2-invalid-after'
                }
            }
            '3' {
                Step 'composer new Ada <ada.fernwood@example.com>'
                Step 'composer set body Hi {{name}}, please see the attached agenda.'
                Step 'composer send'
                Ready
                if (!$Before) {
                    foreach ($kind in 'Subject','Placeholder','Attachment') {
                        $warning = Command 'composer warn state' | ConvertFrom-Json
                        Check ($warning.kind -eq $kind) "Expected the $kind warning"
                        Check ((Command 'composer outbox' | ConvertFrom-Json).accepted.Count -eq 0) "Message left before $kind approval"
                        if ($kind -eq 'Subject') { Shot }
                        if ($kind -eq 'Placeholder') {
                            Check ($warning.msg -match '\{\{name\}\}') 'Missing authored placeholder detail'
                        }
                        Step 'composer warn send'
                        Ready
                    }
                    Check ((Command 'composer outbox' | ConvertFrom-Json).accepted.Count -eq 1) 'The final approval did not send the draft'
                    break
                }
                $warning = Command 'composer warn' | ConvertFrom-Json
                Shot
                Check (($warning.msg -match 'subject.*empty' -and $warning.msg -match '\{\{name\}\}' -and $warning.msg -match 'mention an attachment') -ne $Before.IsPresent) 'Wrong set of warnings'
            }
            '4' {
                Step 'click 108 194'
                Ready
                Step 'open 0'
                Ready
                Shot
                if (!$Before) {
                    Step 'key Tab'
                    Step 'key Enter'
                    Ready
                    Check ((State).title -eq 'Editable draft copy' -and (State).to -match '@' -and (State).copy_notice) 'The draft copy must be editable and keep its recipients'
                    Shot 'comp-4-copy-after'
                }
            }
            '5' {
                Step 'click 110 253'
                Ready
                SelectFirstMessage
                Step 'open a0-sent-m12'
                Ready
                Step 'tool more'
                Ready
                Step 'menu-pick Edit as new'
                Ready
                Shot
                $copy = State
                Check $copy.open 'Edit as new did not open a composer'
                if (!$Before) {
                    Check ($copy.body -match 'Hi Robin' -and $copy.body -notmatch '<(html|div|p)[ >]' -and $copy.attachments.Count -gt 0) 'Edit as new lost readable text or attachments'
                }
            }
            '6' {
                Step 'resize 520 480'
                Step 'composer new'
                Step 'composer set subject No address'
                Step 'composer set body Please review.'
                Step 'composer blur'
                Step 'composer send'
                Start-Sleep -Seconds 4
                Shot
                $state = State
                Check (($state.note -match 'Add at least one recipient' -and $state.focus -match 'Field\(To\)') -ne $Before.IsPresent) 'Autosave or layout hid the recipient error'
                if (!$Before) { Check ($state.save_note -eq 'Draft saved') 'Separate save status was missing' }
                Step 'resize 1280 800'
                Ready
                Shot "comp-6-wide-$suffix"
            }
            '7' {
                ComposeMessage
                Step 'click 602 773'
                Ready
                Step 'click 649 703'
                Step 'click 602 773'
                Ready
                Step 'click 649 736'
                Step 'composer send'
                Step 'composer undo'
                Ready
                Step 'click 602 773'
                Ready
                Shot
                if (!$Before) {
                    Check ((State).delivery.read_receipt -and (State).delivery.request_dsn) 'Undo did not restore the delivery options'
                    Step 'key Escape'
                    Step 'composer close'
                    Ready
                    Step 'pane off'
                    SelectFirstMessage
                    Step 'key r'
                    Step 'composer set body Reply with a filing folder.'
                    Ready
                    Step 'click 637 773'
                    Step 'menu-pick File in folder'
                    Check ((Command 'picker a0-projects') -eq 'ok') 'Could not select the filing folder'
                    Step 'picker move'
                    Check ((State).delivery.file_in[0] -eq 'a0-projects') 'The filing folder was not selected'
                    Step 'composer send'
                    Step 'composer undo'
                    Ready
                    Check ((State).delivery.file_in[0] -eq 'a0-projects') 'Undo did not restore the filing folder'
                    Shot 'comp-7-filing-after'
                }
            }
            '8' {
                Step 'pane off'
                SelectFirstMessage
                Step 'key r'
                Step 'composer set body Please review.'
                Step 'composer pref archiveAfterReply on'
                Step 'composer schedule 0'
                Ready
                Shot
                Check ((State).status -match 'Scheduled to send') 'The demo did not accept the scheduled reply'
            }
            '12' {
                ComposeMessage
                if (!$Before) {
                    Step 'composer fixture-signatures'
                    Ready
                    Check ((State).body -match 'Personal sign-off' -and (State).body -match 'Meeting confirmed') 'Late identities did not insert the initial signature'
                    Shot 'comp-12-late-after'
                }
                Step 'composer from-pick 1'
                Ready
                Shot
                if (!$Before) { Check ((State).body -match 'Work sign-off' -and (State).body -notmatch 'Personal sign-off') 'From kept the previous signature' }
            }
            '14' {
                Step 'composer new'
                Step 'composer templates'
                Ready
                Step 'click 488 298'
                Ready
                if ((State).dialog -match 'Fill') {
                    Step 'key Ctrl+a'
                    Step 'type Ada'
                    Step 'click 846 525'
                }
                Ready
                Check ((State).subject -match 'Following up with') 'The template was not inserted'
                Step 'key Ctrl+z'
                Ready
                Shot
                Check (((State).subject -match 'Following up with') -eq $Before.IsPresent) 'Template undo did not restore the subject'
            }
        }
        Write-Output "COMP-$id $suffix passed ($($scenarios[$id]))"
    } catch {
        Write-Output "COMP-$id $suffix FAILED — $_"
        $failed = $true
    } finally {
        if ($socket) {
            try { $writer.WriteLine('tray quit') } catch {}
            $socket.Dispose()
        }
        if (!$process.WaitForExit(3500)) { $process.Kill() }
        $process.Dispose()
    }
}
if ($failed) { exit 1 }
