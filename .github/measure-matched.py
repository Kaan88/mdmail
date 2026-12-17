import json, os, statistics, subprocess as sp, time

assert os.environ.get('GITHUB_ACTIONS') == 'true'
assert os.environ['GITHUB_REF'] == 'refs/heads/bench/rust-front-20261217'
stable, nightly = '1.100.1', 'nightly-2026-12-16'
samples = {'stable': [], 'night4': [], 'night1': []}
tests = {}
for order in [('stable','night4','night1'), ('night4','night1','stable'), ('night1','stable','night4')]:
    for name in order:
        tool = stable if name == 'stable' else nightly
        env = os.environ.copy()
        env.pop('CARGO_ENCODED_RUSTFLAGS',None)
        env.update(CARGO_PROFILE_TEST_DEBUG='1', CARGO_PROFILE_DEV_DEBUG='1', CARGO_INCREMENTAL='0',
                   RUSTFLAGS='-Cdebuginfo=1' + (' -Zthreads='+name[-1] if tool == nightly else ''))
        print('MODE', name, tool, env['RUSTFLAGS'], 'workers=4 incremental=0',flush=True)
        sp.run(['cargo','+'+tool,'clean'],check=True,env=env)
        cmd = ['cargo','+'+tool,'test','--locked','--offline','-j','4']
        start = time.monotonic()
        sp.run(cmd+['--no-run'],check=True,env=env)
        samples[name].append(round(time.monotonic()-start,3))
        print('COMPILE',json.dumps(samples),flush=True)
        if name not in tests:
            tests[name] = sp.run(cmd,env=env).returncode
            print('SUITE', name, tests[name],flush=True)
print('MEDIAN_WORST',json.dumps({k:[statistics.median(v),max(v)] for k,v in samples.items()}))
print('TEST_EXIT_CODES',json.dumps(tests))
raise SystemExit(int(any(tests.values())))