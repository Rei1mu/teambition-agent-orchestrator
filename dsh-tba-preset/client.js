window.__ModuleLoader__.load({
  id: '@local/dsh-tba-preset',
  factory(require) {
    const React = require('react')
    const { createPortal } = require('react-dom')
    const { useEffect, useMemo, useRef, useState } = React
    const h = React.createElement
    const NS = 'tbaJobSplit'
    const EMPTY = []
    const KILL_ARM_MS = 3_000
    const KILL_FAILED_MS = 4_000
    const SERVE_LIST_PATH = '/tba-serve/listeners'
    const SERVE_KILL_PATH = '/tba-serve/kill'
    const SERVE_POLL_MS = 1_000

    // 普通后台任务栏交给内置 dsh-client-ui-jobs 的 id:'job-list'，这里不再覆盖。
    // 后台监听单列：数据源只有 tba-tool-serve / bridge 暴露的只读 HTTP 视图，
    // 不重新塞回 ctx.jobs，也不参与普通 job 计数。
    function isListener(job) {
      return !!job && job.kind === 'serve'
    }

    function useServeRows() {
      const [rows, setRows] = useState(EMPTY)
      useEffect(() => {
        let alive = true
        let timer
        const load = async () => {
          if (!alive) return
          try {
            const response = await fetch(SERVE_LIST_PATH, { cache: 'no-store' })
            if (response.ok) {
              const value = await response.json()
              if (alive && Array.isArray(value)) {
                setRows(current => JSON.stringify(current) === JSON.stringify(value) ? current : value)
              }
            }
          } catch {}
          if (alive) timer = setTimeout(load, SERVE_POLL_MS)
        }
        void load()
        return () => { alive = false; if (timer !== undefined) clearTimeout(timer) }
      }, [])
      return rows
    }

    function isLive(job) {
      return job.status === 'running' || job.status === 'stopping'
    }

    function isObservable(job) {
      return isLive(job) || (job.output != null && job.output.total > 0)
    }

    function jobDetail(job) {
      return job.progress ?? job.detail
    }

    function ordered(jobs) {
      return [...jobs].sort((left, right) => {
        const liveLeft = isLive(left)
        if (liveLeft !== isLive(right)) return liveLeft ? -1 : 1
        const leftStart = left.startedAt ?? 0
        const rightStart = right.startedAt ?? 0
        if (liveLeft) return leftStart - rightStart
        const leftEnd = left.finishedAt ?? leftStart
        const rightEnd = right.finishedAt ?? rightStart
        const byFinish = rightEnd - leftEnd
        return byFinish !== 0 ? byFinish : leftStart - rightStart
      })
    }

    // 与内置 job-list 同一口径：有 live 行时只数 live，否则数全部。
    function groupCount(rows) {
      const live = rows.filter(isLive).length
      return live > 0 ? live : rows.length
    }

    function statusLabel(status, t) {
      switch (status) {
        case 'running': return t('status.running')
        case 'stopping': return t('status.stopping')
        case 'completed': return t('status.completed')
        case 'killed': return t('status.killed')
        case 'failed': return t('status.failed')
        default: return String(status)
      }
    }

    function dotColor(status) {
      switch (status) {
        case 'running': return 'var(--dsw-alias-state-business-primary)'
        case 'stopping':
        case 'killed': return 'var(--dsw-alias-state-warn-primary)'
        case 'completed': return 'var(--dsw-alias-state-done-primary)'
        case 'failed': return 'var(--dsw-alias-state-error-primary)'
        default: return 'var(--dsw-alias-label-tertiary)'
      }
    }

    function formatDuration(elapsed, t) {
      const total = Math.max(0, Math.floor(elapsed / 1_000))
      const seconds = total % 60
      const minutes = Math.floor(total / 60) % 60
      const hours = Math.floor(total / 3_600)
      if (hours > 0) return t('duration.hm', { hours, minutes })
      if (minutes > 0) return t('duration.ms', { minutes, seconds })
      return t('duration.s', { seconds })
    }

    function observedView(observed, id) {
      if (!observed) return undefined
      const key = String(id)
      return observed[key] !== undefined ? observed[key] : observed[id]
    }

    const rootStyle = {
      position: 'relative',
      display: 'inline-flex',
      alignItems: 'center',
    }
    const MENU_WIDTH = 340
    const MENU_HEIGHT = 420
    const COMPACT_CSS = `
      .tba-listener-count { display: inline; }
      @container (max-width: 460px) {
        .tba-listener-count { display: none; }
      }
      @media (max-width: 900px) {
        .tba-listener-count { display: none; }
      }
    `
    // 与内置 JobListAction.trigger 同构：无边框、透明底、14px 图标 + 12px 计数。
    const triggerStyle = {
      display: 'inline-flex',
      alignItems: 'center',
      gap: '4px',
      minHeight: '28px',
      padding: '3px 4px',
      border: 0,
      borderRadius: 'var(--dsw-radius-sm, 4px)',
      background: 'transparent',
      color: 'var(--dsw-alias-label-tertiary)',
      fontSize: '12px',
      lineHeight: '18px',
      whiteSpace: 'nowrap',
      cursor: 'pointer',
    }
    const iconSlotStyle = {
      position: 'relative',
      display: 'inline-flex',
      flex: '0 0 auto',
      width: '14px',
      height: '14px',
      alignItems: 'center',
      justifyContent: 'center',
    }
    const triggerIconStyle = {
      width: '14px',
      height: '14px',
      color: 'currentColor',
    }
    const liveDotStyle = {
      position: 'absolute',
      right: '-2px',
      bottom: '-1px',
      width: '6px',
      height: '6px',
      borderRadius: '50%',
      background: 'var(--dsw-alias-state-business-primary)',
    }
    const stateDotStyle = {
      flex: '0 0 auto',
      width: '8px',
      height: '8px',
      borderRadius: '50%',
    }
    const durationStyle = {
      flex: '0 0 auto',
      color: 'var(--dsw-alias-label-tertiary)',
      fontSize: '11px',
      fontVariantNumeric: 'tabular-nums',
    }
    const menuStyle = {
      position: 'fixed',
      zIndex: 100,
      boxSizing: 'border-box',
      width: MENU_WIDTH + 'px',
      maxWidth: 'calc(100vw - 16px)',
      maxHeight: MENU_HEIGHT + 'px',
      overflowY: 'auto',
      padding: '8px',
      border: '1px solid var(--dsw-alias-border-l2)',
      borderRadius: '8px',
      background: 'var(--dsw-alias-bg-layer-2)',
      color: 'var(--dsw-alias-label-primary)',
      boxShadow: 'var(--dsw-elevation-prominent)',
      fontSize: '12px',
    }
    const sectionStyle = { marginBottom: '8px' }
    const sectionTitleStyle = {
      padding: '4px 6px',
      color: 'var(--dsw-alias-label-tertiary)',
      fontSize: '11px',
      fontWeight: 600,
    }
    const listStyle = { margin: 0, padding: 0, listStyle: 'none' }
    const rowStyle = { borderTop: '1px solid var(--dsw-alias-border-l1)' }
    const rowLineStyle = { display: 'flex', alignItems: 'center', gap: '4px' }
    const rowButtonStyle = {
      flex: '1 1 auto',
      minWidth: 0,
      display: 'flex',
      alignItems: 'center',
      gap: '6px',
      padding: '6px',
      border: 0,
      background: 'transparent',
      color: 'inherit',
      textAlign: 'left',
      cursor: 'pointer',
    }
    const rowStaticStyle = {
      flex: '1 1 auto',
      minWidth: 0,
      display: 'flex',
      alignItems: 'center',
      gap: '6px',
      padding: '6px',
    }
    const labelStyle = {
      flex: '0 1 auto',
      overflow: 'hidden',
      textOverflow: 'ellipsis',
      whiteSpace: 'nowrap',
    }
    const metaStyle = {
      flex: '1 1 auto',
      minWidth: 0,
      color: 'var(--dsw-alias-label-tertiary)',
      overflow: 'hidden',
      textOverflow: 'ellipsis',
      whiteSpace: 'nowrap',
    }
    const stopStyle = {
      flex: '0 0 auto',
      padding: '2px 6px',
      border: '1px solid var(--dsw-alias-border-l2)',
      borderRadius: '4px',
      background: 'var(--dsw-alias-interactive-bg-hover)',
      color: 'var(--dsw-alias-label-secondary)',
      fontSize: '11px',
      cursor: 'pointer',
    }
    const panelStyle = {
      margin: '0 6px 6px',
      padding: '6px',
      maxHeight: '180px',
      overflow: 'auto',
      borderRadius: '4px',
      background: 'var(--dsw-alias-bg-layer-2)',
      color: 'var(--dsw-alias-label-secondary)',
      fontFamily: 'monospace',
      fontSize: '11px',
      whiteSpace: 'pre-wrap',
      wordBreak: 'break-all',
    }
    const noticeStyle = {
      margin: '0 6px 6px',
      padding: '4px 6px',
      borderRadius: '4px',
      background: 'var(--dsw-alias-interactive-bg-hover)',
      color: 'var(--dsw-alias-label-secondary)',
      fontSize: '11px',
    }
    const noticeErrorStyle = { ...noticeStyle, color: 'var(--dsw-alias-state-error-primary)' }

    function OutputPanel({ job, observed, t }) {
      const view = observedView(observed, job.id)
      const text = view && typeof view.text === 'string' ? view.text : ''
      return h('div', null,
        view && view.gapBefore
          ? h('div', { style: noticeStyle }, t('output.gap'))
          : null,
        view && view.error !== undefined
          ? h('div', { style: noticeErrorStyle }, t('output.error', { error: view.error }))
          : null,
        h('pre', { style: panelStyle }, text || t('output.empty')))
    }

    function ServeListenerAction({ useJobs, killJob, t }) {
      const observed = useJobs(s => s.observed)
      const [open, setOpen] = useState(false)
      const [expandedKey, setExpandedKey] = useState(undefined)
      const [killPhase, setKillPhase] = useState(null)
      const [now, setNow] = useState(Date.now())
      const rootRef = useRef(null)
      const triggerRef = useRef(null)
      const menuRef = useRef(null)
      const [menuPosition, setMenuPosition] = useState({ top: 0, left: 0 })

      const serveRows = useServeRows()
      const rows = useMemo(
        () => ordered(serveRows.filter(isListener)),
        [serveRows],
      )
      const hasLiveRow = useMemo(() => rows.some(isLive), [rows])
      const listenerCount = groupCount(rows)
      const hasRows = rows.length > 0

      useEffect(() => {
        if (!open || !hasLiveRow) return
        setNow(Date.now())
        const timer = setInterval(() => setNow(Date.now()), 1_000)
        return () => clearInterval(timer)
      }, [open, hasLiveRow])

      const countText = t(listenerCount === 1 ? 'count.listeners.one' : 'count.listeners.other', { count: listenerCount })

      function placeMenu() {
        const rect = triggerRef.current && triggerRef.current.getBoundingClientRect()
        if (!rect) return
        let left = rect.right - MENU_WIDTH
        if (left < 8 || left + MENU_WIDTH > window.innerWidth) left = 8
        let top = rect.bottom + 6
        if (top + MENU_HEIGHT > window.innerHeight) top = 8
        setMenuPosition({ top, left })
      }

      useEffect(() => {
        if (!open) return
        const onPointerDown = event => {
          const inTrigger = rootRef.current && rootRef.current.contains(event.target)
          const inMenu = menuRef.current && menuRef.current.contains(event.target)
          if (!inTrigger && !inMenu) setOpen(false)
        }
        const onKeyDown = event => {
          if (event.key !== 'Escape') return
          setOpen(false)
          if (triggerRef.current) triggerRef.current.focus()
        }
        document.addEventListener('pointerdown', onPointerDown)
        document.addEventListener('keydown', onKeyDown)
        return () => {
          document.removeEventListener('pointerdown', onPointerDown)
          document.removeEventListener('keydown', onKeyDown)
        }
      }, [open])

      useEffect(() => {
        if (!open) return
        queueMicrotask(() => {
          const button = menuRef.current && menuRef.current.querySelector('button')
          if (button) button.focus()
        })
      }, [open])

      useEffect(() => {
        if (!hasRows) setOpen(false)
      }, [hasRows])

      useEffect(() => {
        if (expandedKey === undefined || rows.some(job => String(job.id) === expandedKey)) return
        setExpandedKey(undefined)
      }, [rows, expandedKey])

      useEffect(() => {
        if (!killPhase || killPhase.state === 'pending') return
        const timer = setTimeout(
          () => setKillPhase(null),
          killPhase.state === 'armed' ? KILL_ARM_MS : KILL_FAILED_MS,
        )
        return () => clearTimeout(timer)
      }, [killPhase])

      useEffect(() => {
        if (!killPhase) return
        if (!rows.some(job => String(job.id) === killPhase.key && job.status === 'running')) {
          setKillPhase(null)
        }
      }, [rows, killPhase])

      if (!hasRows) return null

      function pressKill(job) {
        const key = String(job.id)
        if (!killPhase || killPhase.key !== key || killPhase.state !== 'armed') {
          setKillPhase({ key, state: 'armed' })
          return
        }
        setKillPhase({ key, state: 'pending' })
        Promise.resolve(killJob(job))
          .then(ok => {
            setKillPhase(current => current && current.key === key && !ok
              ? { key, state: 'failed' }
              : current)
          })
          .catch(() => {
            setKillPhase(current => current && current.key === key
              ? { key, state: 'failed' }
              : current)
          })
      }

      function renderRow(job) {
        const key = String(job.id)
        const detail = jobDetail(job)
        const status = statusLabel(job.status, t)
        const observable = isObservable(job)
        const expanded = observable && expandedKey === key
        const phase = killPhase && killPhase.key === key ? killPhase.state : 'idle'
        const live = isLive(job)
        const startedAt = Number(job.startedAt ?? 0)
        const endedAt = Number(live ? now : (job.finishedAt ?? job.startedAt ?? 0))
        const durationText = formatDuration(endedAt - startedAt, t)
        const durationTitle = t(live ? 'duration.title.live' : 'duration.title.done', { duration: durationText })
        const content = [
          h('span', {
            key: 'state',
            style: { ...stateDotStyle, background: dotColor(job.status) },
            'aria-hidden': true,
          }),
          h('span', { key: 'label', style: labelStyle, title: job.label }, job.label),
          h('span', { key: 'meta', style: metaStyle, title: detail ?? status },
            job.kind + ' · ' + (detail ?? status)),
          h('span', {
            key: 'duration',
            style: durationStyle,
            title: durationTitle,
            'aria-label': durationTitle,
          }, durationText),
        ]
        const main = observable
          ? h('button', {
              type: 'button',
              style: rowButtonStyle,
              'aria-expanded': expanded,
              'aria-label': t(expanded ? 'row.collapse' : 'row.expand', { label: job.label }),
              title: t(expanded ? 'row.collapse' : 'row.expand', { label: job.label }),
              onClick: () => setExpandedKey(current => current === key ? undefined : key),
            }, content)
          : h('div', { style: rowStaticStyle }, content)
        const stop = job.status === 'running'
          ? h('button', {
              type: 'button',
              style: stopStyle,
              disabled: phase === 'pending',
              'aria-label': t(phase === 'failed' ? 'kill.failed'
                : phase === 'armed' ? 'kill.confirm'
                : 'kill.stop', { label: job.label }),
              title: t(phase === 'failed' ? 'kill.failed'
                : phase === 'armed' ? 'kill.confirm'
                : 'kill.stop', { label: job.label }),
              onClick: () => pressKill(job),
            }, t(phase === 'armed' ? 'kill.confirmAction'
              : phase === 'pending' ? 'kill.pending'
              : phase === 'failed' ? 'kill.failed.action'
              : 'kill.action'))
          : null
        return h('li', { key, style: rowStyle },
          h('div', { style: rowLineStyle }, main, stop),
          expanded
            ? h(OutputPanel, { job, observed, t })
            : null)
      }

      return h('div', { ref: rootRef, style: rootStyle },
        h('button', {
          ref: triggerRef,
          type: 'button',
          style: triggerStyle,
          'aria-expanded': open,
          'aria-label': countText,
          title: countText,
          onClick: () => {
            if (!open) placeMenu()
            setOpen(current => !current)
          },
          onKeyDown: event => {
            if (event.key !== 'ArrowDown') return
            event.preventDefault()
            placeMenu()
            setOpen(true)
          },
        },
          h('span', { style: iconSlotStyle, 'aria-hidden': true },
            h('svg', {
              viewBox: '0 0 16 16',
              width: 14,
              height: 14,
              fill: 'none',
              style: triggerIconStyle,
              focusable: 'false',
            },
              h('rect', {
                x: 2,
                y: 2.5,
                width: 12,
                height: 4.5,
                rx: 1,
                stroke: 'currentColor',
                strokeWidth: 1.2,
              }),
              h('rect', {
                x: 2,
                y: 9,
                width: 12,
                height: 4.5,
                rx: 1,
                stroke: 'currentColor',
                strokeWidth: 1.2,
              })),
            hasLiveRow ? h('span', { style: liveDotStyle }) : null),
          h('span', { className: 'tba-listener-count' }, countText)),
        open
          ? createPortal(
              h('div', {
                ref: menuRef,
                role: 'menu',
                'aria-label': t('list.aria'),
                style: { ...menuStyle, top: menuPosition.top, left: menuPosition.left },
              },
                h('div', { style: sectionStyle },
                  h('div', { style: sectionTitleStyle }, t('section.listeners')),
                  h('ul', { style: listStyle }, rows.map(renderRow)))),
              document.body,
            )
          : null)
    }

    return {
      inject: ['jobs', 'slots', 'locale'],
      apply(ctx) {
        ctx.effect(() => {
          const style = document.createElement('style')
          style.setAttribute('data-tba-listener-count', 'compact')
          style.textContent = COMPACT_CSS
          document.head.appendChild(style)
          return () => style.remove()
        }, 'dsh-tba-preset: listener count compact style')
        ctx.effect(() => ctx.locale.register(NS, {
          zh: {
            'count.listeners.one': '{count} 个后台监听',
            'count.listeners.other': '{count} 个后台监听',
            'list.aria': '后台监听',
            'section.listeners': '后台监听',
            'status.running': '运行中',
            'status.stopping': '停止中',
            'status.completed': '已完成',
            'status.killed': '已终止',
            'status.failed': '失败',
            'duration.s': '{seconds} 秒',
            'duration.ms': '{minutes} 分 {seconds} 秒',
            'duration.hm': '{hours} 小时 {minutes} 分',
            'duration.title.live': '已运行 {duration}',
            'duration.title.done': '用时 {duration}',
            'kill.stop': '停止 {label}',
            'kill.confirm': '再按一次确认停止',
            'kill.confirmAction': '确认停止',
            'kill.pending': '正在停止',
            'kill.failed': '停止失败，点此重试',
            'kill.failed.action': '重试停止',
            'kill.action': '停止',
            'row.expand': '展开 {label} 的输出',
            'row.collapse': '收起 {label} 的输出',
            'output.empty': '暂无输出',
            'output.gap': '……较早的输出已丢弃……',
            'output.error': '实时输出流中断：{error}',
          },
          en: {
            'count.listeners.one': '{count} background listener',
            'count.listeners.other': '{count} background listeners',
            'list.aria': 'Background listeners',
            'section.listeners': 'Background listeners',
            'status.running': 'running',
            'status.stopping': 'stopping',
            'status.completed': 'completed',
            'status.killed': 'killed',
            'status.failed': 'failed',
            'duration.s': '{seconds}s',
            'duration.ms': '{minutes}m {seconds}s',
            'duration.hm': '{hours}h {minutes}m',
            'duration.title.live': 'running for {duration}',
            'duration.title.done': 'ran for {duration}',
            'kill.stop': 'Stop {label}',
            'kill.confirm': 'Press again to confirm stop',
            'kill.confirmAction': 'Confirm stop',
            'kill.pending': 'Stopping',
            'kill.failed': 'Stop failed, retry',
            'kill.failed.action': 'Retry stop',
            'kill.action': 'Stop',
            'row.expand': 'Expand output of {label}',
            'row.collapse': 'Collapse output of {label}',
            'output.empty': 'No output yet',
            'output.gap': '… earlier output dropped …',
            'output.error': 'live output stream interrupted: {error}',
          },
        }), 'dsh-tba-preset: listener dictionaries')
        // 独立 slot：不覆盖内置 job-list（普通后台任务栏恢复 DSH 原样）。
        ctx.slots.inject('conversation.session.header.actions', () => ctx.slots.register({
          name: 'conversation.session.header.actions',
          id: 'tba-listener-list',
          order: 21,
          locale: NS,
          inject: () => ({
            hooks: { jobs: ctx.jobs.state },
            killJob: async job => {
              if (!job || job.kind !== 'serve') return false
              const response = await fetch(SERVE_KILL_PATH, {
                method: 'POST',
                headers: { 'content-type': 'application/json' },
                body: JSON.stringify({ job_id: String(job.id) }),
              })
              return response.ok
            },
          }),
        }, ServeListenerAction))
      },
    }
  },
})
