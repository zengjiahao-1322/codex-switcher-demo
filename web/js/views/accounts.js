import { $, api } from '../api.js';
import { refresh } from '../main.js';
import { accountData, pendingRequests, setAccountData, state } from '../store.js';
import { showTab } from '../tabs.js';
import { busy, rowButton, status, tag } from '../ui.js';
import {
  chooseSource,
  confirmSwitchRestart,
  officialTarget,
  renderSelect,
  renderSources,
  selectedAccount,
  startSwitch,
  switchPending,
} from '../clients/codex/sources.js';
import { renderSummary, renderSwitchProgress } from './status.js';

// 保存的账号只在管理区维护，所有使用操作统一到来源选择器。
export const accountStatus = (text) => {
  $('account-status').textContent = text || '';
};
export let accountTimer = null,
  lastQuotaLogin = null;
export const quotaRefreshing = new Set();
// 只使用近期成功读取、尚未重置的窗口；旧缓存和读取失败不推断为额度耗尽。
// maxAge 仅供列表展示上次读数（标为旧数据）；提醒和备用账号建议使用默认的 10 分钟。
export function accountWindow(account, bucketId, maxAge = 600000) {
  const quota = account.quota;
  if (
    account.pendingLogin ||
    quota?.status !== 'ok' ||
    Date.now() - Date.parse(quota.checkedAt) > maxAge ||
    !Number.isFinite(Date.parse(quota.checkedAt))
  )
    return null;
  const bucket = bucketId
    ? quota.buckets?.find((b) => b.id === bucketId)
    : quota.buckets?.find((b) => b.id === 'codex') || quota.buckets?.[0];
  const windows = (bucket?.windows || []).filter(
    (w) => Number.isFinite(w.remainingPercent) && (!w.resetsAt || w.resetsAt * 1000 > Date.now()),
  );
  return windows.length
    ? windows.reduce((low, w) => (w.remainingPercent < low.remainingPercent ? w : low))
    : null;
}
export function accountRemaining(account, bucketId, maxAge) {
  return accountWindow(account, bucketId, maxAge)?.remainingPercent ?? null;
}
export const windowName = (w) =>
  w.minutes == null
    ? '额度窗口'
    : w.minutes % 1440 === 0
      ? w.minutes / 1440 + '天'
      : w.minutes % 60 === 0
        ? w.minutes / 60 + '小时'
        : w.minutes + '分钟';
export function renderQuotaNotice() {
  const box = $('quota-notice');
  box.replaceChildren();
  const current = state?.current.official && accountData?.items.find((a) => a.current);
  const low = current ? accountWindow(current) : null;
  box.hidden = low === null || low.remainingPercent > 20;
  if (box.hidden) return;
  box.append(
    document.createTextNode(
      '当前账号「' +
        current.label +
        '」的' +
        windowName(low) +
        '额度仅剩 ' +
        Math.round(low.remainingPercent) +
        '%。',
    ),
  );
  const bucketId = (current.quota.buckets.find((b) => b.id === 'codex') || current.quota.buckets[0])
    .id;
  const alternative = accountData.items
    .filter((a) => !a.current && accountRemaining(a, bucketId) > 20)
    .sort((a, b) => accountRemaining(b, bucketId) - accountRemaining(a, bucketId))[0];
  if (alternative) {
    box.append(document.createTextNode('「' + alternative.label + '」同类订阅额度尚有余量。'));
    // 一键换号：确认后直接切换，不需要先选中再点“切换”；只手动，不自动轮换。
    const button = rowButton(
      '换到「' + alternative.label + '」',
      async () => {
        if (!(await confirmSwitchRestart('切换到「' + alternative.label + '」？'))) return;
        chooseSource('account:' + alternative.id);
        status('正在准备应用账号…');
        await startSwitch('accountSwitch', {
          id: alternative.id,
          reloadEditors: $('reload-editors').checked,
        });
      },
      accountStatus,
    );
    button.disabled = switchPending();
    box.append(button);
  }
  box.append(document.createTextNode('不会自动切换；如有额外额度，以官方计费为准。'));
}
// 可用的重置按过期时间排序，最早过期的在前；不过期的排最后。
const resetList = (q) =>
  [...(q?.resetCreditList || [])].sort(
    (a, b) => (a.expiresAt ?? Infinity) - (b.expiresAt ?? Infinity),
  );
const expiry = (seconds) =>
  new Date(seconds * 1000).toLocaleString('zh-CN', {
    month: 'numeric',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
// compact 用于账号管理列表：一行摘要；完整进度条在选中来源的详情里。
export function quotaNode(q, compact = false) {
  const box = document.createElement('div');
  box.className = 'quota';
  const note = (text, cls = '') => {
    const line = document.createElement('small');
    line.className = cls;
    line.textContent = text;
    box.append(line);
  };
  if (!q) {
    note('额度尚未读取');
    return box;
  }
  // 当前账号的令牌即将由 Codex 续期时，后台暂不查询，避免顶掉正在使用的登录；这不是错误。
  if (q.status === 'deferred') {
    note(q.message);
    if (q.checkedAt)
      note('上次成功读取：' + new Date(q.checkedAt).toLocaleString('zh-CN'), 'quota-time');
    return box;
  }
  if (q.status === 'error') {
    // 失败时不再把旧 buckets 当成当前额度展示，避免“凭证失效但额度正常”的误解。
    note(q.error || '本次额度读取失败', 'quota-error');
    if (q.checkedAt)
      note('上次成功读取：' + new Date(q.checkedAt).toLocaleString('zh-CN'), 'quota-time');
    return box;
  }
  if (compact) {
    note(
      q.buckets
        .flatMap((b) =>
          b.windows.map(
            (w) =>
              (q.buckets.length > 1 ? b.name + ' ' : '') +
              windowName(w) +
              ' ' +
              (w.remainingPercent == null ? '未返回' : Math.round(w.remainingPercent) + '%'),
          ),
        )
        .join(' · ') +
        (q.resetCredits > 0
          ? ' · 可重置 ' +
            q.resetCredits +
            ' 次' +
            (resetList(q)[0]?.expiresAt ? '（最早 ' + expiry(resetList(q)[0].expiresAt) + ' 到期）' : '')
          : '') +
        ' · 更新于 ' +
        new Date(q.checkedAt).toLocaleString('zh-CN', {
          month: 'numeric',
          day: 'numeric',
          hour: '2-digit',
          minute: '2-digit',
        }),
      'quota-summary',
    );
    return box;
  }
  const time = (n) =>
    new Date(n * 1000).toLocaleString('zh-CN', {
      month: 'numeric',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    });
  for (const b of q.buckets || []) {
    if (q.buckets.length > 1 || b.id !== 'codex') note(b.name, 'quota-bucket');
    for (const w of b.windows) {
      const line = document.createElement('div');
      line.className = 'quota-window';
      const label = document.createElement('div');
      label.className = 'quota-line';
      const title = document.createElement('span'),
        value = document.createElement('b');
      title.textContent = windowName(w);
      value.textContent =
        w.remainingPercent == null
          ? '未返回比例'
          : '剩余 ' + Math.round(w.remainingPercent * 10) / 10 + '%';
      label.append(title, value);
      line.append(label);
      if (w.remainingPercent != null) {
        const bar = document.createElement('progress');
        bar.max = 100;
        bar.value = w.remainingPercent;
        bar.setAttribute('aria-label', title.textContent + '剩余额度');
        line.append(bar);
      }
      if (w.resetsAt) {
        const reset = document.createElement('small');
        reset.className = 'quota-time';
        reset.textContent = time(w.resetsAt) + ' 重置';
        line.append(reset);
      }
      box.append(line);
    }
    if (b.credits?.unlimited) note('额外额度：不限量');
    else if (b.credits?.balance != null) note('额外额度余额：' + b.credits.balance);
  }
  // 官方给的“用量上限重置”次数和每次的过期时间；Codex 版本太旧读不到时不显示。
  if (q.resetCredits != null) {
    note('可用的重置次数：' + q.resetCredits);
    for (const c of resetList(q))
      note(
        (c.title ? c.title + ' · ' : '') + (c.expiresAt ? expiry(c.expiresAt) + ' 到期' : '不过期'),
        'quota-time',
      );
  }
  if (q.checkedAt)
    note(
      (q.status === 'error' ? '上次成功读取：' : '更新于 ') +
        new Date(q.checkedAt).toLocaleString('zh-CN'),
      'quota-time',
    );
  return box;
}
const day = (iso) =>
  new Date(iso).toLocaleDateString('zh-CN', { month: 'numeric', day: 'numeric' });
const stamp = (iso) =>
  new Date(iso).toLocaleString('zh-CN', {
    month: 'numeric',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
export function ago(iso) {
  const minutes = Math.round((Date.now() - Date.parse(iso)) / 60000);
  return minutes < 1
    ? '刚刚'
    : minutes < 60
      ? minutes + ' 分钟前'
      : minutes < 1440
        ? Math.round(minutes / 60) + ' 小时前'
        : Math.round(minutes / 1440) + ' 天前';
}
// 会员到期时间来自登录令牌（官方最近一次核对订阅时写入）；没有这项时不显示。
const livePlan = (a) => a.quota?.buckets?.find((b) => b.plan && b.plan !== 'unknown')?.plan;
export const accountPlan = (a) => livePlan(a) || a.plan;
const subscriptionPast = (a) =>
  !!a.subscriptionUntil && Date.parse(a.subscriptionUntil) < Date.now();
const liveUntil = (a) => a.quota?.subscriptionUntil;
const willRenew = (a) => a.quota?.subscriptionWillRenew === true;
const PLAN_NAMES = {
  free: 'Free',
  go: 'Go',
  plus: 'Plus',
  prolite: 'Pro 100',
  pro: 'Pro 200',
  promax: 'Pro 500',
  team: 'Business',
  business: 'Business',
  enterprise: 'Enterprise',
  edu: 'Edu',
};
export const workspaceName = (ws) =>
  ws?.name || (ws?.structure === 'personal' ? '个人空间' : 'Business 工作区');
const workspacePlan = (plan) => PLAN_NAMES[plan] || plan || '';
const STATUS_LABELS = {
  free: '免费至',
  discounted: '优惠至',
  trial: '试用至',
  renewal: '下次账单',
  canceled: '不续费，可用至',
  expires: '会员到期',
};
const liveStatus = (a) => {
  const status = a.quota?.subscriptionStatus;
  return status?.date || status?.kind === 'delinquent' ? status : null;
};
const statusText = (status) =>
  status.kind === 'delinquent'
    ? '付款待确认'
    : status.kind === 'planChange'
      ? '变更为 ' + (PLAN_NAMES[status.plan] || status.plan) + ' ' + day(status.date)
      : STATUS_LABELS[status.kind] + ' ' + day(status.date);
export const membershipExpired = (a) =>
  liveUntil(a)
    ? Date.parse(liveUntil(a)) < Date.now()
    : subscriptionPast(a) && accountPlan(a) === 'free';
const renewed = (a) => subscriptionPast(a) && !!livePlan(a) && livePlan(a) !== 'free';
export function membership(a) {
  if (liveStatus(a)) return statusText(liveStatus(a));
  if (liveUntil(a)) return (willRenew(a) ? '下次账单 ' : '会员到期 ') + day(liveUntil(a));
  if (!a.subscriptionUntil) return '';
  if (willRenew(a)) return '下次账单 ' + day(a.subscriptionUntil);
  if (renewed(a)) return '已续期，新日期待官方更新';
  if (subscriptionPast(a) && !membershipExpired(a)) return '会员日期待官方更新';
  return membershipExpired(a)
    ? '会员已于 ' + day(a.subscriptionUntil) + ' 到期'
    : '会员到期 ' + day(a.subscriptionUntil);
}
export function accountFacts(a) {
  const facts = document.createElement('dl');
  facts.className = 'facts';
  const fact = (name, value, cls = '') => {
    const dt = document.createElement('dt'),
      dd = document.createElement('dd');
    dt.textContent = name;
    dd.textContent = value;
    dd.className = cls;
    facts.append(dt, dd);
  };
  fact('套餐', accountPlan(a));
  if (a.workspaceName || a.structure === 'workspace')
    fact('工作区', a.workspaceName || 'Business 工作区');
  const status = liveStatus(a);
  if (status) {
    fact('会员状态', statusText(status));
    if (status.nextBill) fact('下次账单', day(status.nextBill));
    if (status.discountAfter) fact('优惠', status.discountAfter + ' 个账单周期后开始');
  }
  if (!status && (liveUntil(a) || a.subscriptionUntil))
    fact(
      willRenew(a) ? '下次账单' : '会员到期',
      willRenew(a)
        ? day(liveUntil(a) || a.subscriptionUntil)
        : liveUntil(a)
          ? day(liveUntil(a))
          : subscriptionPast(a) && !membershipExpired(a)
            ? membership(a)
            : stamp(a.subscriptionUntil) +
              (membershipExpired(a)
                ? '（已到期）'
                : '（还剩 ' +
                  Math.ceil((Date.parse(a.subscriptionUntil) - Date.now()) / 86400000) +
                  ' 天）'),
      willRenew(a) || !membershipExpired(a) ? '' : 'warn',
    );
  fact(
    '额度读取',
    a.quota?.checkedAt
      ? stamp(a.quota.checkedAt) + '（' + ago(a.quota.checkedAt) + '）'
      : '尚未读取',
  );
  if (a.refreshedAt) fact('登录刷新', stamp(a.refreshedAt) + '（' + ago(a.refreshedAt) + '）');
  if (a.renewal)
    fact(
      '登录续期',
      renewalText(a.renewal),
      a.renewal.state === 'relogin' ? 'warn' : '',
    );
  return facts;
}
function renewalText(r) {
  if (r.state === 'auto') return r.due ? '等待自动续期' : '下次自动续期 ' + day(r.at);
  return {
    retry: '续期失败，稍后自动重试',
    codex: '由 Codex 续期',
    remote: 'SSH 服务器使用中',
    relogin: '需要重新登录',
    pending: '等待应用新登录',
    unknown: '无法判断',
  }[r.state];
}
const canRenew = (a) => ['auto', 'retry'].includes(a.renewal?.state);
function renewButton(a) {
  return rowButton(
    '立即续期',
    async () => {
      await api('accountRenew', { id: a.id });
      await refreshAccounts();
    },
    accountStatus,
  );
}
function workspaceSeats(a, disabled) {
  const list = a.workspaces || [];
  if (!list.length) return null;
  const box = document.createElement('div');
  box.className = 'workspace-seats';
  const title = document.createElement('small');
  title.textContent = '同账号其他席位';
  const actions = document.createElement('div');
  actions.className = 'actions';
  for (const ws of list) {
    const name = workspaceName(ws);
    const plan = workspacePlan(ws.plan);
    const label = ws.savedId
      ? '切到「' + name + '」'
      : '添加席位「' + name + (plan ? ' · ' + plan : '') + '」';
    const button = rowButton(
      label,
      async () => {
        if (ws.savedId) {
          chooseSource('account:' + ws.savedId);
          return;
        }
        await beginLogin(null, ws);
      },
      accountStatus,
    );
    button.disabled = disabled;
    actions.append(button);
  }
  box.append(title, actions);
  return box;
}
export function renderSelectedQuota() {
  const a = selectedAccount(),
    box = $('official-quota');
  box.hidden = !officialTarget() || !a;
  box.replaceChildren();
  if (a) {
    box.append(accountFacts(a), quotaNode(a.quota));
    const seats = workspaceSeats(
      a,
      switchPending() || ['starting', 'waiting'].includes(accountData?.login?.status),
    );
    if (seats) box.append(seats);
    if (a.quota?.errorKind === 'auth_invalid')
      box.append(rowButton('重新登录', () => beginLogin(a.id), accountStatus));
    const busy = quotaRefreshing.has(a.id),
      b = rowButton(busy ? '正在读取…' : '刷新此账号额度', () => refreshQuota(a.id), accountStatus);
    b.disabled = busy;
    box.append(b);
    if (canRenew(a)) box.append(renewButton(a));
    if (a.quota?.resetCredits > 0) box.append(resetButton(a));
  }
}
// 用掉一次官方的“用量上限重置”：先用最早过期的那次；额度立即恢复，下次周限额重置时间往后挪。
function resetButton(a) {
  const button = rowButton(
    '用掉 1 次重置',
    async () => {
      const first = resetList(a.quota)[0];
      if (
        !confirm(
          '用掉「' +
            a.label +
            '」的 1 次重置' +
            (first?.expiresAt ? '（' + expiry(first.expiresAt) + ' 到期的那次）' : '') +
            '？\n使用限额会立即恢复；下次周限额重置时间会改为你下次在 Codex 里发消息后的 7 天。',
        )
      )
        return;
      quotaRefreshing.add(a.id);
      renderAccounts();
      try {
        const r = await api('accountQuotaReset', first ? { id: a.id, creditId: first.id } : { id: a.id });
        const row = accountData?.items.find((x) => x.id === a.id);
        if (row) row.quota = r.items.find((q) => q.id === a.id);
        accountStatus(r.message);
      } finally {
        quotaRefreshing.delete(a.id);
        renderAccounts();
      }
    },
    accountStatus,
  );
  button.disabled = quotaRefreshing.has(a.id);
  return button;
}
// 读取额度时官方可能续期令牌，套餐和会员时间随之变化；只合并这些字段，
// 不替换整份账号数据，避免覆盖其他账号正在进行的刷新结果。
const ACCOUNT_INFO = [
  'email',
  'plan',
  'workspaceName',
  'structure',
  'workspaces',
  'sharedSession',
  'subscriptionUntil',
  'subscriptionCheckedAt',
  'refreshedAt',
  'renewal',
];
async function syncAccountInfo(ids) {
  const fresh = await api('accounts', {});
  for (const id of ids) {
    const row = accountData.items.find((a) => a.id === id),
      next = fresh.items.find((a) => a.id === id);
    if (row && next) for (const key of ACCOUNT_INFO) row[key] = next[key];
  }
  renderAccounts();
}
// 每读一个账号，后台都要启动一个官方 Codex 进程；批量时最多同时读 3 个，避免一次拉起几十个进程。
const QUOTA_PARALLEL = 3;
async function readQuota(id) {
  try {
    const r = await api('accountQuota', { id }),
      row = accountData?.items.find((a) => a.id === id);
    if (row) row.quota = r.items.find((q) => q.id === id);
  } catch (e) {
    const row = accountData?.items.find((a) => a.id === id);
    if (row) row.quota = { ...row.quota, status: 'error', error: e.message };
  } finally {
    quotaRefreshing.delete(id);
    renderAccounts();
  }
}
export async function refreshQuota(id) {
  // 批量刷新拆成多个账号请求，谁先返回就先更新谁，全部结束后统一同步一次账号信息；
  // 不触发全局“切换中”状态，避免覆盖用户正在编辑的模型或来源。
  const ids = (id ? [id] : (accountData?.items || []).map((a) => a.id)).filter(
    (one) => !quotaRefreshing.has(one),
  );
  if (!ids.length) return;
  // 排队中的账号也算“正在刷新”，按钮和“正在刷新 N 个”按全部待读数量显示。
  for (const one of ids) quotaRefreshing.add(one);
  renderAccounts();
  const queue = [...ids];
  await Promise.all(
    Array.from({ length: Math.min(QUOTA_PARALLEL, queue.length) }, async () => {
      while (queue.length) await readQuota(queue.shift());
    }),
  );
  await syncAccountInfo(ids);
}
export function renderAccounts() {
  if (!accountData) return;
  const data = accountData,
    switching = switchPending();
  $('account-count').textContent = data.items.length;
  $('account-summary').textContent =
    data.credentialsNotice || '保存登录供切换使用，添加不会自动启用。';
  $('account-list').replaceChildren();
  for (const a of data.items) {
    const row = document.createElement('div');
    row.className = 'prow';
    const info = document.createElement('div');
    info.className = 'account-info';
    info.append(document.createTextNode(a.label), tag(accountPlan(a)));
    if (a.workspaceName && !a.label.includes(a.workspaceName))
      info.append(tag(a.workspaceName, 'muted'));
    // 本机 Codex 的 auth.json 保存的是这个账号：用 API 时它不算“正在使用”，但刷新时会被重新收录，所以不能移除。
    const local = a.current && !state?.current.official;
    if (a.current && state?.current.official)
      info.append(
        tag(a.pendingLogin ? '登录已更新 · 待应用' : '正在使用', a.pendingLogin ? 'muted' : 'done'),
      );
    if (local) info.append(tag('本机登录', 'muted'));
    const email = document.createElement('small');
    email.textContent =
      (a.label === a.email ? 'ChatGPT 官方账号' : a.email) +
      (local ? ' · 本机 Codex 保存的是这个账号的登录，切换到其他官方账号后才能移除' : '');
    info.append(email);
    const acts = document.createElement('div');
    acts.className = 'actions';
    info.append(quotaNode(a.quota, true));
    const seats = workspaceSeats(
      a,
      switching || ['starting', 'waiting'].includes(data.login?.status),
    );
    if (seats) info.append(seats);
    const quotaButton = rowButton(
      quotaRefreshing.has(a.id) ? '正在读取…' : '刷新额度',
      () => refreshQuota(a.id),
      accountStatus,
    );
    acts.append(quotaButton);
    if (canRenew(a)) acts.append(renewButton(a));
    if (a.quota?.resetCredits > 0) acts.append(resetButton(a));
    acts.append(
      rowButton(
        '重新登录',
        async () => {
          await beginLogin(a.id);
        },
        accountStatus,
      ),
    );
    acts.append(
      rowButton(
        '改名',
        async () => {
          const label = prompt('账号名称', a.label);
          if (label === null) return;
          await api('accountRename', { id: a.id, label });
          await refreshAccounts();
        },
        accountStatus,
      ),
    );
    if (!a.current)
      acts.append(
        rowButton(
          '移除',
          async () => {
            await api('accountRemove', { id: a.id });
            await refreshAccounts();
          },
          accountStatus,
        ),
      );
    for (const b of acts.children)
      b.disabled =
        switching ||
        ['starting', 'waiting'].includes(data.login?.status) ||
        quotaRefreshing.has(a.id);
    quotaButton.disabled = quotaRefreshing.has(a.id);
    row.append(info, acts);
    $('account-list').append(row);
  }
  const login = data.login,
    waiting = login?.status === 'waiting';
  $('login-panel').hidden = !waiting;
  $('account-add').disabled = waiting || switching || pendingRequests.has($('account-add'));
  $('quota-refresh').disabled =
    !data.items.length || data.items.every((a) => quotaRefreshing.has(a.id));
  $('quota-refresh').textContent = quotaRefreshing.size
    ? '正在刷新 ' + quotaRefreshing.size + ' 个账号…'
    : '刷新全部额度';
  renderSelectedQuota();
  // 额度变化要同步到来源卡片和状态卡；state 可能晚于账号返回。
  if (state) {
    renderSources();
    renderSummary();
  }
  if (waiting) {
    $('login-message').textContent = login.message;
    $('login-link').href = login.authUrl;
  }
}
export let lastJobMessage = '';
export let reloadWatchUntil = 0;
export async function refreshAccounts() {
  const wasSwitching = switchPending();
  const data = setAccountData(await api('accounts', {})),
    login = data.login,
    switching = switchPending();
  renderAccounts();
  renderSwitchProgress();
  if (login?.status === 'waiting') accountStatus('等待官方页面完成登录…');
  else if (login && ['done', 'error', 'cancelled'].includes(login.status))
    accountStatus(login.message);
  const job = data.switchJob;
  if (job) {
    const key = JSON.stringify(job);
    if (key !== lastJobMessage && (switching || accountTimer))
      status(
        job.message +
          (job.status === 'error' ? '\n如需排查，可在“编辑器与诊断”导出诊断日志发给维护者。' : ''),
      );
    lastJobMessage = key;
  }
  if (state) {
    renderSelect(true);
    renderSummary();
  }
  const windows = job?.editorReload?.results || [];
  const waitingReload = windows.some((w) => ['pending', 'received'].includes(w.status));
  if (wasSwitching && !switching) reloadWatchUntil = Date.now() + 30000;
  if (waitingReload && job?.finishedAt)
    reloadWatchUntil = Math.max(reloadWatchUntil, Date.parse(job.finishedAt) + 30000);
  const active =
    login?.status === 'waiting' || switching || (waitingReload && Date.now() < reloadWatchUntil);
  if (wasSwitching && !switching) await refresh();
  if (!active && accountTimer) {
    clearInterval(accountTimer);
    accountTimer = null;
  }
  if (login?.status === 'done' && login.accountId !== lastQuotaLogin) {
    lastQuotaLogin = login.accountId;
    queueMicrotask(() => refreshQuota(login.accountId).catch((e) => accountStatus(e.message)));
  }
  if (active) watchAccounts();
  return data;
}
export function watchAccounts() {
  if (!accountTimer)
    accountTimer = setInterval(
      () =>
        refreshAccounts().catch((e) => {
          status(e.message);
          clearInterval(accountTimer);
          accountTimer = null;
        }),
      1500,
    );
}
export async function beginLogin(id, workspace = null) {
  accountStatus(
    id
      ? '正在准备重新登录…'
      : workspace
        ? '正在打开「' + workspaceName(workspace) + '」工作区登录…'
        : '正在打开官方登录…',
  );
  const body = id
    ? { id }
    : workspace
      ? { workspaceId: workspace.accountId, workspaceName: workspaceName(workspace).slice(0, 80) }
      : {};
  const login = await api('accountLogin', body);
  showTab('accounts');
  $('login-panel').hidden = false;
  $('login-message').textContent = login.message;
  $('login-link').href = login.authUrl;
  watchAccounts();
  await refreshAccounts();
}
$('account-add').onclick = () => busy($('account-add'), () => beginLogin(), accountStatus);
$('quota-refresh').onclick = () => refreshQuota().catch((e) => accountStatus(e.message));
$('login-cancel').onclick = () =>
  busy(
    $('login-cancel'),
    async () => {
      await api('accountLoginCancel', {});
      await refreshAccounts();
    },
    accountStatus,
  );

