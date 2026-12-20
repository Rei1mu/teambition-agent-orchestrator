
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$start = [System.Diagnostics.ProcessStartInfo]::new($env:DSH_NODE_EXECUTABLE)
$js = "const fs=require('node:fs'),z=require('node:zlib');const t=z.zstdDecompressSync(fs.readFileSync(process.argv[1])).toString('utf8');let n=0;for(const l of t.split(/\r?\n/)){if(l.includes('报告')&&l.includes('tba')){console.log('LINE '+(++n)+' '+l.slice(0,3000));}}console.log('TOTAL_LINES '+t.split(/\r?\n/).length)"
foreach ($argument in @('-e', $js, '--', 'C:\Users\user\.dsh\sessions\--D-dev-mcp--\session-c0c043f7-c5aa-4b20-ab5f-e0130f6ba50a\session.v4.jsonl.zstd')) { $start.ArgumentList.Add($argument) }
$start.Environment['ELECTRON_RUN_AS_NODE'] = '1'
$start.UseShellExecute = $false
$start.RedirectStandardOutput = $true
$start.RedirectStandardError = $true
$start.StandardOutputEncoding = [System.Text.Encoding]::UTF8
$start.StandardErrorEncoding = [System.Text.Encoding]::UTF8
$process = [System.Diagnostics.Process]::Start($start)
$stderr = $process.StandardError.ReadToEndAsync()
$stdout = $process.StandardOutput.ReadToEnd()
$process.WaitForExit()
[Console]::Out.Write($stdout); [Console]::Error.Write($stderr.Result)
exit $process.ExitCode
