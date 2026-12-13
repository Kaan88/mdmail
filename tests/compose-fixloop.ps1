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
    'r1' = 'template_undo_keeps_only_the_later_recipient'
    'r2' = 'late_forward_keeps_the_new_composer_and_focus'
    'r4' = 'resend_after_undo_warns_about_the_missing_file'
    'r5' = 'truncated_reader_body_cannot_be_forwarded'
    'r6' = 'body_undo_works_after_switching_signatures'
    'r8' = 'combined_warnings_wrap_and_scroll_at_minimum_width'
    'r11' = 'malformed_recipient_has_inline_error_and_focus'
    'r12' = 'retry_accepts_a_fresh_enter_as_soon_as_visible'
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

function FromEdit([string]$Address) {
    Step 'click 1245 106'
    Step 'key Ctrl+a'
    Step "type $Address"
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
                Check (($state.to -match 'ada@') -eq $Before.IsPresent -and $state.to -match 'pat@example.org') 'Template undo left an unintended recipient'
                Check (!$state.subject) 'Template undo left the template subject'
                Step 'composer set subject Message for Pat only'
                Step 'composer set body Hello Pat.'
                Step 'composer send'
                $outgoing = (Command 'composer outbox' | ConvertFrom-Json).sent[-1]
                Check (($outgoing -match 'ada@') -eq $Before.IsPresent -and $outgoing -match 'pat@example.org') 'The outgoing envelope differs from the corrected recipients'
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
