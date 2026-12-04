"""Real browser acceptance for a disposable, first-setup loopback fleet (web + worker)."""
import argparse, asyncio, ipaddress, os, secrets, time
from pathlib import Path
from urllib.parse import urlsplit, urlencode
from playwright.async_api import async_playwright, expect

ROOT = None
ORIGIN = None
ADMIN = '/admin?section=extensions'
SUFFIX = secrets.token_hex(4)
PASS = secrets.token_urlsafe(27)
NODE = 'io.github.nyabia.node-load'
CTRL = 'io.github.nyabia.registration-capacity'

async def start(channel):
    global pw, browser, admin, member, guest, invited, ap, mp, gp, ip
    pw = await async_playwright().start()
    browser = await pw.chromium.launch(channel=channel, headless=True, args=['--disable-background-networking'])
    async def context():
        c = await browser.new_context(viewport={'width':1150,'height':950},service_workers='block')
        await c.route('**/*', lambda r: r.continue_() if r.request.url.startswith(ORIGIN+'/') else r.abort())
        return c
    admin,member,guest,invited = [await context() for _ in range(4)]
    ap,mp,gp,ip = [await c.new_page() for c in (admin,member,guest,invited)]

async def auth(page, name, route='/signup'):
    assert route.startswith('/signup') or route=='/login'
    await page.goto(ORIGIN+route)
    await page.locator('a[data-dioxus-id]').first.wait_for(state='attached')
    await page.locator('form.login-card #username').fill('ops_'+name+'_'+SUFFIX)
    await page.locator('#password').fill(PASS)
    await page.locator('form.login-card button[type=submit]').click()
    await page.wait_for_url(ORIGIN+'/app',timeout=25_000)

async def manual(enabled):
    await ap.goto(ORIGIN+'/admin?section=general')
    await ap.locator('#registration-open').set_checked(enabled)
    await ap.locator('form.site-editor button[type=submit]').click()
    await expect(ap.locator('.save-success')).to_be_visible()

async def signups():
    public = await (await guest.request.get(ORIGIN+'/api/site')).json()
    if public.get('initial_setup') is not True:
        raise RuntimeError('requires a fresh, disposable instance')
    await auth(ap,'admin')
    await manual(True)
    await auth(mp,'member')
    await mp.goto(ORIGIN+ADMIN)
    await expect(mp.locator('.admin-restricted')).to_be_visible()
    assert await mp.get_by_role('heading',name='서버 노드 부하').count()==0
    await ap.goto(ORIGIN+ADMIN)
    await expect(ap.get_by_role('heading',name='서버 노드 부하',exact=True)).to_be_visible()
    await expect(ap.get_by_role('heading',name='일반 가입 수용량',exact=True)).to_be_visible()

async def get_status(ctx, pkg, point):
    path = '/api/admin/operations/status?'+urlencode({'id':pkg,'digest':digests[pkg],'point':point})
    return await ctx.request.get(ORIGIN+path)

async def checks():
    global digests
    packages = await (await admin.request.get(ORIGIN+'/api/admin/extensions')).json()
    digests = {p['id']:p['digest'] for p in packages}
    for ctx,expected in [(guest,401),(member,403)]:
        r = await get_status(ctx,NODE,'admin.node-load/v1')
        assert r.status==expected,(r.status,expected)
        r = await ctx.request.post(ORIGIN+'/api/admin/operations/capacity',headers={'Origin':ORIGIN},data={'id':CTRL,'digest':digests[CTRL],'limits':None})
        assert r.status==expected,(r.status,expected)
    r = await get_status(admin,CTRL,'admin.node-load/v1'); assert r.status==404,r.status
    r = await get_status(admin,NODE,'admin.node-load/v1'); assert r.ok,r.status
    s = await r.json()
    assert s['current'] and s['web']>=1 and s['workers']>=1
    fresh = [n for n in s['nodes'] if n['fresh']]
    assert len(fresh)>=2 and len({n['id'] for n in fresh})==len(fresh)
    assert all(n['pool_limit']>0 and n['cpu_percent'] is not None and n['resident_kib']>0 for n in fresh)
    r = await get_status(admin,CTRL,'registration.capacity/v1'); c=await r.json()
    assert c['limits'] is None and not c['nodes'] and c['ordinary_open'] and c['reason']=='metrics'
    await ap.locator('details:has(summary)').filter(has_text='DB 연결').first.locator('summary').click()
    await ap.get_by_role('heading',name='서버 노드 부하',exact=True).locator('..').screenshot(path=str(ROOT/'admin-node-load.png'))
    load_card = ap.locator('section.settings-card').filter(has=ap.locator('p > code', has_text=NODE))
    await load_card.get_by_role('button', name='비활성화', exact=True).click()
    await expect(load_card.get_by_role('button', name='활성화', exact=True)).to_be_visible()
    await expect(load_card.get_by_role('heading', name='서버 노드 부하', exact=True)).to_have_count(0)
    assert (await get_status(admin, NODE, 'admin.node-load/v1')).status == 404
    await load_card.get_by_role('button', name='활성화', exact=True).click()
    await expect(load_card.get_by_role('heading', name='서버 노드 부하', exact=True)).to_be_visible()
    print('permissions + distinct current reporter roles:', [(n['role'],n['cpu_percent'] is not None,n['resident_kib'] is not None) for n in s['nodes']])

async def set_limits(users):
    await ap.goto(ORIGIN+ADMIN)
    await ap.get_by_label('정상 웹 노드당 활성 계정 한도').fill(str(users))
    async with ap.expect_response(lambda r: r.url.endswith('/api/admin/operations/capacity') and r.request.method=='POST') as saved:
        await ap.get_by_role('button',name='자동 조절 설정 저장').click()
    assert (await saved.value).ok

async def decision(reason,opened,timeout=25):
    # The controller uses shared wall-clock samples, not HTTP reads, for debounce.
    deadline=time.monotonic()+timeout
    while True:
        s=await (await get_status(admin,CTRL,'registration.capacity/v1')).json()
        if s['ordinary_open']==opened and s['reason']==reason: return s
        if time.monotonic()>=deadline: raise RuntimeError('decision missing: '+reason+'; observed '+s['reason'])
        await asyncio.sleep(1)

async def overload_invite():
    await set_limits(1)
    s=await decision('users',False)
    assert s['active_users']>=2
    p=await (await guest.request.get(ORIGIN+'/api/site')).json()
    assert not p['registration_open'] and not any(k in p for k in ('nodes','active_users','queue_depth','reason'))
    await gp.goto(ORIGIN+'/signup'); await expect(gp.locator('.login-card')).to_be_visible()
    assert await gp.locator('form.login-card #password').count()==0
    await expect(gp.locator('.login-card')).to_contain_text('공개 가입이 닫혀 있습니다')
    denied = await guest.request.post(ORIGIN+'/api/signup', headers={'Origin': ORIGIN},
        data={'username':'ops_denied_'+SUFFIX,'password':PASS,'captcha':None}, max_redirects=0)
    assert denied.status == 403, denied.status
    await ap.goto(ORIGIN+ADMIN)
    panel=ap.get_by_role('heading',name='일반 가입 수용량',exact=True).locator('..')
    await expect(panel).to_contain_text('활성 계정이 수용 한도에 도달했습니다.')
    await panel.screenshot(path=str(ROOT/'capacity-closed.png'))
    await ap.goto(ORIGIN+'/admin?section=invitations')
    await ap.locator('form:has(#invitation-max-uses) button[type=submit]').click()
    invite=await ap.locator('#created-invitation-url').input_value()
    assert invite.startswith(ORIGIN+'/signup#')
    await auth(ip,'invite',invite[len(ORIGIN):])
    print('capacity closed + active accounts + guest UI + redeemed one-use invitation')

async def recovery():
    # Isolated fixture: one serving role + one worker, three distinct active accounts.
    await set_limits(4)
    await decision('warming', False)
    await manual(False)
    await decision('manual',False)
    await manual(True)
    s = await decision('open', True, timeout=70)
    assert s['web'] == 1 and s['active_users'] == 3
    await gp.goto(ORIGIN+'/signup'); await expect(gp.locator('form.login-card #username')).to_be_visible()
    async def request_slot(i):
        c = await pw.request.new_context()
        try:
            r = await c.post(ORIGIN+'/api/signup', headers={'Origin':ORIGIN}, max_redirects=0,
                data={'username':f'ops_slot{i}_{SUFFIX}', 'password':PASS, 'captcha':None})
            return r.status
        finally:
            await c.dispose()
    assert sorted(await asyncio.gather(request_slot(1), request_slot(2))) == [200,403], 'only one remaining slot'
    await manual(False); await decision('manual',False)
    await ap.goto(ORIGIN+ADMIN)
    async with ap.expect_response(lambda r: r.url.endswith('/api/admin/operations/capacity') and r.request.method=='POST'):
        await ap.get_by_role('button',name='자동 조절 끄고 측정만 하기').click()
    await manual(True); await decision('metrics',True)
    print('recovery debounce + admin manual override + metrics-only reset')

async def finish():
    await browser.close(); await pw.stop()

async def main(args):
    global ORIGIN, ROOT
    origin = urlsplit(args.origin)
    if origin.scheme not in {'http','https'} or origin.username or origin.password or origin.query or origin.fragment or origin.path not in {'','/'} or not ipaddress.ip_address(origin.hostname).is_loopback:
        raise ValueError('only a numeric loopback origin is permitted')
    ORIGIN = args.origin.rstrip('/')
    ROOT = Path(args.output).resolve()
    ROOT.mkdir(parents=True,exist_ok=True)
    os.environ.update(TMP=str(ROOT), TEMP=str(ROOT), TMPDIR=str(ROOT))
    await start(args.channel)
    try:
        for phase in (signups, checks, overload_invite, recovery):
            try:
                await phase()
            except Exception as err:
                # WebDriver diagnostics may include an invitation URL; do not persist them.
                raise RuntimeError(f'{phase.__name__}: {type(err).__name__}') from None
    finally:
        await finish()

if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--fresh-fixture', dest='origin', required=True, help='disposable numeric loopback origin; creates accounts, changes site and plugin settings')
    p.add_argument('--output', required=True, help='scratch directory for synthetic screenshots and temporary browser files')
    p.add_argument('--channel', help='Playwright Chromium channel, e.g. msedge')
    asyncio.run(main(p.parse_args()))
