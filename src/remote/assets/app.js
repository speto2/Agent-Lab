const POLL_MS = 2000;
const REQUEST_MS = 8000;
const NOTICE_MS = 6000;
const CONFIRM_CHARS = 300;
const TOKEN_KEY = 'agent-lab-token';

const $ = (id) => document.getElementById(id);

const state = {
  token: localStorage.getItem(TOKEN_KEY),
  overview: null,
  overviewVersion: '',
  chatId: null,
  chatVersion: '',
  chatNodes: new Map(),
  drafts: new Map(),
  acting: false,
};

function el(tag, className, ...children) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  node.append(...children.filter((child) => child !== null));
  return node;
}

function button(label, className, onClick) {
  const node = el('button', className, label);
  node.type = 'button';
  node.disabled = state.acting;
  node.addEventListener('click', onClick);
  return node;
}

class ApiError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

async function api(method, path, body) {
  const headers = {};
  if (state.token) headers.Authorization = `Bearer ${state.token}`;
  if (body) headers['Content-Type'] = 'application/json';
  let response;
  try {
    response = await fetch(path, {
      method,
      headers,
      body: body ? JSON.stringify(body) : undefined,
      signal: AbortSignal.timeout(REQUEST_MS),
    });
  } catch {
    throw new ApiError(0, 'PC unreachable');
  }
  if (response.status === 502 || response.status === 503) {
    throw new ApiError(0, 'PC unreachable');
  }
  const data = await response.json().catch(() => null);
  if (!response.ok) {
    throw new ApiError(response.status, data?.error ?? `Error ${response.status}`);
  }
  if (!data) throw new ApiError(0, 'PC unreachable');
  return data;
}

function setText(id, text) {
  if ($(id).textContent !== text) $(id).textContent = text;
}

const painted = new Map();
function paint(id, data, build) {
  const content = JSON.stringify([data, state.acting]);
  if (painted.get(id) === content) return;
  painted.set(id, content);
  $(id).replaceChildren(...build());
}

function showConnection(text) {
  setText('connection', text);
  $('connection').hidden = !text;
}

let noticeTimer;
function notify(text) {
  $('notice').textContent = text;
  $('notice').hidden = false;
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => { $('notice').hidden = true; }, NOTICE_MS);
}

function forgetToken() {
  localStorage.removeItem(TOKEN_KEY);
  state.token = null;
  state.overview = null;
  state.overviewVersion = '';
  render();
}

function route() {
  const [, view, id] = location.hash.split('/');
  if (!state.token) return { view: 'pair' };
  if (view === 'agent' && id) return { view: 'chat', id };
  if (view === 'approvals') return { view: 'approvals' };
  return { view: 'list' };
}

function time(at) {
  return at ? new Date(at).toLocaleString([], { dateStyle: 'short', timeStyle: 'short' }) : '';
}

const STALL_TITLES = {
  permission_block: 'Blocked by a permission',
  agent_error: 'Turn failed',
  pending_action: 'Waiting for approval',
  rejected_action: 'Action refused',
  failed_run: 'Workflow failed',
};

function needsDecision(stall) {
  return stall.kind === 'permission_block' || stall.kind === 'pending_action';
}

function stallCard(stall, linked) {
  const title = [STALL_TITLES[stall.kind], stall.agent].filter(Boolean).join(': ');
  const subject = stall.action ?? stall.workflow;
  const card = el(
    'article',
    `card stall ${stall.kind}`,
    el('h3', '', title),
    subject ? el('p', 'text', subject) : null,
    el('p', 'text', stall.message),
    el('p', 'muted', time(stall.at)),
  );
  if (stall.prompt) {
    card.append(el('details', '', el('summary', '', 'Blocked prompt'), el('p', 'text', stall.prompt)));
  }
  const actions = stallActions(stall);
  if (linked && stall.agent_id) {
    const open = el('a', 'button', 'Open chat');
    open.href = `#/agent/${stall.agent_id}`;
    actions.push(open);
  }
  if (actions.length) card.append(el('div', 'actions', ...actions));
  return card;
}

function clip(text) {
  const chars = [...text];
  return chars.length > CONFIRM_CHARS
    ? `${chars.slice(0, CONFIRM_CHARS).join('')}... (full text under "Blocked prompt")`
    : text;
}

function stallActions(stall) {
  if (stall.kind === 'pending_action') {
    const path = `/api/actions/${stall.action_id}`;
    const question = `Approve "${stall.action}" for ${stall.agent}?\n\nIt ${stall.message}.`;
    return [
      button('Approve', 'danger', () => {
        if (confirm(question)) act('POST', `${path}/approve`);
      }),
      button('Reject', '', () => act('POST', `${path}/reject`)),
    ];
  }
  if (stall.kind === 'permission_block') {
    const path = `/api/agents/${stall.agent_id}/permission`;
    const resolve = (choice) => act('POST', path, { choice, block: stall.block });
    const onceQuestion = `Run this message again in Auto for ${stall.agent}?\n\nBlocked: ${stall.message}\n\nMessage: ${clip(stall.prompt ?? '')}`;
    return [
      stall.prompt ? button('Approve once (Auto)', 'primary', () => {
        if (confirm(onceQuestion)) resolve('once');
      }) : null,
      button('Switch agent to Auto', 'danger', () => {
        if (confirm(`Switch ${stall.agent} to Auto for all later turns?`)) resolve('switch');
      }),
      button('Dismiss', '', () => resolve('dismiss')),
    ].filter(Boolean);
  }
  return [];
}

function agentCard(agent) {
  const details = [agent.kind, agent.provider, agent.terminal_open ? 'terminal open on the PC' : null];
  const card = el(
    'a',
    'card',
    el('h3', '', agent.name),
    el('p', agent.busy ? 'busy' : 'muted', agent.status),
    agent.attention ? el('p', 'attention', agent.attention) : null,
    el('p', 'muted', details.filter(Boolean).join(' · ')),
  );
  card.href = `#/agent/${agent.id}`;
  return card;
}

function renderList() {
  const { agents, stalls } = state.overview;
  paint('stalls', stalls, () => [
    ...(stalls.length ? [el('h2', '', 'Needs attention')] : []),
    ...stalls.map((stall) => stallCard(stall, true)),
  ]);
  const labs = new Map();
  for (const agent of agents) {
    labs.set(agent.lab_id, [...(labs.get(agent.lab_id) ?? []), agent]);
  }
  paint('agents', agents, () => [...labs.values()].flatMap((members) => [
    el('h2', '', members[0].lab || 'No Lab'),
    ...members.map(agentCard),
  ]));
}

function renderApprovals() {
  const waiting = state.overview.stalls.filter(needsDecision);
  paint('approvals', waiting, () => (waiting.length
    ? waiting.map((stall) => stallCard(stall, true))
    : [el('p', 'muted', 'Nothing is waiting for approval.')]));
}

function renderChatState() {
  const agent = state.overview?.agents.find((a) => a.id === state.chatId);
  $('title').textContent = agent?.name ?? 'Chat';
  setText('chat-status', agent?.status ?? '');
  $('chat-status').className = agent?.busy ? 'busy' : 'muted';
  const stalls = (state.overview?.stalls ?? []).filter((s) => s.agent_id === state.chatId && needsDecision(s));
  paint('chat-stalls', stalls, () => stalls.map((stall) => stallCard(stall, false)));
  $('send').disabled = !agent || agent.busy || agent.terminal_open || state.acting;
  $('message').placeholder = agent?.terminal_open
    ? 'A terminal is open on the PC. Close it to send.'
    : 'Message';
  $('stop').hidden = !agent?.busy;
  $('stop').disabled = state.acting;
}

function messageNode(message) {
  const label = [message.role === 'WorkflowHandoff' ? 'Workflow' : message.role, time(message.at)];
  if (message.streaming) label.push('writing...');
  const node = el(
    'article',
    `message ${message.role}`,
    el('p', 'muted', label.join(' · ')),
    message.text ? el('p', 'text', message.text) : null,
  );
  if (message.tools.length) {
    const items = message.tools.map((tool) => el('li', '', `${tool.summary} (${tool.status})`));
    const failed = message.tools.filter((tool) => tool.status === 'Failed' || tool.status === 'Blocked');
    const count = `${message.tools.length} tool ${message.tools.length === 1 ? 'call' : 'calls'}`;
    const heading = failed.length ? `${count}, ${failed.length} failed or blocked` : count;
    node.append(el('details', 'muted', el('summary', '', heading), el('ul', '', ...items)));
  }
  return node;
}

function renderMessages(messages) {
  const page = document.documentElement;
  const atBottom = page.scrollHeight - page.scrollTop - page.clientHeight < 120;
  const first = state.chatNodes.size === 0;
  const nodes = new Map();
  for (const message of messages) {
    const content = JSON.stringify(message);
    const known = state.chatNodes.get(message.id);
    if (known?.content === content) {
      nodes.set(message.id, known);
      continue;
    }
    const node = messageNode(message);
    const wasOpen = known?.node.querySelector('details')?.open;
    if (wasOpen) node.querySelector('details')?.setAttribute('open', '');
    nodes.set(message.id, { content, node });
  }
  state.chatNodes = nodes;
  $('messages').replaceChildren(
    ...(nodes.size ? [...nodes.values()].map((entry) => entry.node) : [el('p', 'muted', 'No messages yet.')]),
  );
  if (first || atBottom) page.scrollTop = page.scrollHeight;
}

function render() {
  const { view, id } = route();
  for (const name of ['pair', 'list', 'approvals', 'chat']) $(`${name}-view`).hidden = view !== name;
  $('composer').hidden = view !== 'chat';
  $('back').hidden = view === 'pair' || view === 'list';
  const waiting = state.overview?.stalls.filter(needsDecision).length ?? 0;
  $('approvals-link').hidden = view === 'pair' || view === 'approvals';
  $('approvals-link').textContent = waiting ? `Approvals (${waiting})` : 'Approvals';

  if (view === 'chat') {
    if (state.chatId !== id) openChat(id);
    renderChatState();
    return;
  }
  closeChat();
  $('title').textContent = view === 'approvals' ? 'Approvals' : 'Agent Lab';
  if (!state.overview) return;
  if (view === 'list') renderList();
  if (view === 'approvals') renderApprovals();
}

function openChat(id) {
  closeChat();
  state.chatId = id;
  $('message').value = state.drafts.get(id) ?? '';
}

function closeChat() {
  if (state.chatId) state.drafts.set(state.chatId, $('message').value);
  state.chatId = null;
  state.chatVersion = '';
  state.chatNodes = new Map();
  $('messages').replaceChildren();
}

async function loadOverview() {
  const data = await api('GET', `/api/overview?v=${state.overviewVersion}`);
  if (data.unchanged || !state.token) return;
  state.overview = { agents: data.agents, stalls: data.stalls };
  state.overviewVersion = data.version;
  render();
}

async function loadMessages() {
  const id = state.chatId;
  if (!id) return;
  let data;
  try {
    data = await api('GET', `/api/agents/${encodeURIComponent(id)}/messages?v=${state.chatVersion}`);
  } catch (error) {
    if (error.status === 404 && state.chatId !== id) return;
    throw error;
  }
  if (data.unchanged || state.chatId !== id) return;
  state.chatVersion = data.version;
  renderMessages(data.messages);
}

let refreshing = false;
let refreshAgain = false;
async function refresh() {
  if (!state.token || document.hidden) return;
  if (refreshing) {
    refreshAgain = true;
    return;
  }
  refreshing = true;
  try {
    await loadOverview();
    await loadMessages();
    showConnection('');
  } catch (error) {
    handleLoadError(error);
  } finally {
    refreshing = false;
  }
  if (refreshAgain) {
    refreshAgain = false;
    await refresh();
  }
}

function handleLoadError(error) {
  if (error.status === 401) {
    showConnection('');
    forgetToken();
    notify('This device is not paired. Pair it again.');
  } else if (error.status === 404) {
    notify(error.message);
    location.hash = '#/';
  } else {
    showConnection(error instanceof ApiError ? error.message : 'Something went wrong on this page');
  }
}

async function act(method, path, body) {
  if (state.acting) return false;
  state.acting = true;
  render();
  let ok = false;
  try {
    const data = await api(method, path, body);
    notify(data.message);
    ok = true;
  } catch (error) {
    if (error.status === 401) handleLoadError(error);
    else if (error.status === 0) notify('PC unreachable. This may still have gone through, so check before you retry.');
    else notify(error.message);
  } finally {
    state.acting = false;
    render();
  }
  refresh();
  return ok;
}

$('composer').addEventListener('submit', async (event) => {
  event.preventDefault();
  const id = state.chatId;
  const text = $('message').value.trim();
  if (!text || !id || $('send').disabled) return;
  const sent = await act('POST', `/api/agents/${encodeURIComponent(id)}/messages`, { text });
  if (!sent) return;
  if (state.chatId === id && $('message').value.trim() === text) $('message').value = '';
  if (state.drafts.get(id)?.trim() === text) state.drafts.delete(id);
});

$('message').addEventListener('keydown', (event) => {
  if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) $('composer').requestSubmit();
});

$('stop').addEventListener('click', () => {
  if (confirm('Stop this turn?')) act('POST', `/api/agents/${encodeURIComponent(state.chatId)}/stop`);
});

$('pair-form').addEventListener('submit', async (event) => {
  event.preventDefault();
  const submit = event.submitter;
  if (submit) submit.disabled = true;
  try {
    const data = await api('POST', '/api/pair', {
      code: $('pair-code').value.trim(),
      device: $('pair-device').value.trim(),
    });
    state.token = data.token;
    localStorage.setItem(TOKEN_KEY, data.token);
    $('pair-form').reset();
    $('notice').hidden = true;
    render();
    refresh();
  } catch (error) {
    notify(error.message);
  } finally {
    if (submit) submit.disabled = false;
  }
});

addEventListener('hashchange', () => {
  scrollTo(0, 0);
  render();
  refresh();
});
document.addEventListener('visibilitychange', refresh);

async function poll() {
  await refresh();
  setTimeout(poll, POLL_MS);
}

render();
poll();
