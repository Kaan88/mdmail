import os,time,subprocess as sp,statistics,json
s='stable'
n='nightly-2026-12-16'
samples={'stable':[],'night4':[],'night1':[]}
for order in [('stable','night4','night1'),('night4','night1','stable'),('night1','stable','night4')]:
    for name in order:
        tool=s if name=='stable' else n
        env=os.environ.copy()
        if tool==n:env['RUSTFLAGS']='-Zthreads='+name[-1]
        # Only this hosted job owns the ephemeral checkout.
        sp.run(['cargo','+'+tool,'clean'],check=True,env=env)
        cmd=['cargo','+'+tool,'test','--locked','-j','4']
        start=time.monotonic()
        sp.run(cmd+['--no-run'],env=env,check=True)
        samples[name].append(round(time.monotonic()-start,2))
        print('COMPILE',json.dumps(samples),flush=True)
        if len(samples[name])==1:sp.run(cmd,env=env,check=True)
print('MEDIAN_WORST',json.dumps({k:[statistics.median(v),max(v)] for k,v in samples.items()}))