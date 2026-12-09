window.__ModuleLoader__.load({
  id: 'dsh-tba-bridge',
  factory(require) {
    const React = require('react')
    const h = React.createElement
    const NS = 'settings.tbaBridge'
    const SEP = String.fromCharCode(0)

    const zh = {
      nav: 'TBA bridge',
      title: 'TBA bridge 模型设置',
      wake: '唤醒模型（lead 会话）',
      dispatch: '派活模型（子代理）',
      local: '自选模型（tbaptc_local）',
      wakeDesc: '远程 wake / lead 会话使用的模型；选择后自动保存。',
      dispatchDesc: '派活 / 子代理使用的模型；选择后自动保存。',
      localDesc: 'tbaptc_local 的唤醒与派活共用此模型；其它预设不受影响。',
      fetchModels: '获取可用模型',
      loadingModels: '正在获取模型…',
      modelsReady: '已获取模型数：',
      noModels: '当前 DSH 没有可列出的模型。',
      modelFailed: '获取模型失败：',
      failures: '部分 provider 获取失败',
      select: '选择模型…',
      notFetched: '点击「获取可用模型」后选择。',
      current: '当前',
      loading: '读取配置中…',
      unavailable: '当前 DSH 未提供 dsh-tba-bridge 的配置项。',
      saved: '已保存',
      saveFailed: '保存失败，请重试。',
      model: '模型',
    }
    const en = {
      nav: 'TBA bridge',
      title: 'TBA bridge model settings',
      wake: 'Wake model (lead sessions)',
      dispatch: 'Dispatch model (subagents)',
      local: 'Custom model (tbaptc_local)',
      wakeDesc: 'Model for remote wake / lead sessions; the choice is saved automatically.',
      dispatchDesc: 'Model for dispatch / subagents; the choice is saved automatically.',
      localDesc: 'Shared by tbaptc_local wake and dispatch; other presets are unaffected.',
      fetchModels: 'Fetch available models',
      loadingModels: 'Fetching models…',
      modelsReady: 'Models fetched: ',
      noModels: 'DSH currently advertises no models.',
      modelFailed: 'Failed to fetch models: ',
      failures: 'Some providers failed',
      select: 'Select a model…',
      notFetched: 'Click Fetch available models to choose.',
      current: 'current',
      loading: 'Loading configuration…',
      unavailable: 'dsh-tba-bridge configuration is not served by this DSH.',
      saved: 'Saved',
      saveFailed: 'Save failed; please retry.',
      model: 'Model',
    }

    // 与 DSH 设置页自己的 select 同一组 token：
    // dsh-client-ui-settings-models/ModelsSection.module.css 的 .input 用
    // bg-layer-1 / label-primary / border-l4 / radius-md；深色别名写在
    // body[data-ds-dark-theme] 上，浅色在 body 上，color-scheme 由 :root 提供。
    const S = {
      section: { marginTop: 24, paddingTop: 16, borderTop: '1px solid var(--dsw-alias-border-l2)' },
      title: { fontSize: 16, fontWeight: 600, margin: '0 0 12px', color: 'var(--dsw-alias-label-primary)' },
      actions: { display: 'flex', alignItems: 'center', gap: 10, marginBottom: 12, flexWrap: 'wrap' },
      button: {
        padding: '6px 10px', borderRadius: 'var(--dsw-radius-md)', cursor: 'pointer',
        border: '0.5px solid var(--dsw-alias-border-l4)',
        background: 'var(--dsw-alias-bg-layer-1)', color: 'var(--dsw-alias-label-primary)', font: 'inherit',
      },
      group: { marginBottom: 18 },
      groupTitle: { fontSize: 14, fontWeight: 600, margin: '0 0 4px', color: 'var(--dsw-alias-label-primary)' },
      desc: { fontSize: 12, color: 'var(--dsw-alias-label-secondary)', margin: '0 0 10px' },
      row: { display: 'grid', gridTemplateColumns: '110px 1fr', gap: 8, alignItems: 'center', marginBottom: 8 },
      label: { fontSize: 13, color: 'var(--dsw-alias-label-primary)' },
      select: {
        width: '100%', boxSizing: 'border-box', padding: '6px 8px',
        border: '0.5px solid var(--dsw-alias-border-l4)', borderRadius: 'var(--dsw-radius-md)',
        background: 'var(--dsw-alias-bg-layer-1)', color: 'var(--dsw-alias-label-primary)',
        font: 'inherit', colorScheme: 'inherit',
      },
      option: {
        background: 'var(--dsw-alias-bg-layer-1)', color: 'var(--dsw-alias-label-primary)',
      },
      note: { fontSize: 13, color: 'var(--dsw-alias-label-secondary)' },
      hint: { fontSize: 12, color: 'var(--dsw-alias-label-dimmed)', margin: '4px 0 0 118px' },
      error: { fontSize: 13, color: 'var(--dsw-alias-label-primary)', margin: '0 0 10px' },
      failures: { fontSize: 12, color: 'var(--dsw-alias-label-secondary)', margin: '0 0 12px' },
    }

    const asString = (value) => value === undefined || value === null ? '' : String(value)
    const toDraft = (value) => {
      const source = value && typeof value === 'object' ? value : {}
      const nested = (key) => source[key] && typeof source[key] === 'object' ? source[key] : {}
      const wake = nested('wakeModel')
      const dispatch = nested('dispatchModel')
      const local = nested('localModel')
      return {
        wakeModel: {
          provider: asString(source.wakeProvider ?? wake.provider),
          model: asString(source.wakeModelId ?? wake.model),
        },
        dispatchModel: {
          provider: asString(source.dispatchProvider ?? dispatch.provider),
          model: asString(source.dispatchModelId ?? dispatch.model),
        },
        localModel: {
          provider: asString(source.localProvider ?? local.provider),
          model: asString(source.localModelId ?? local.model),
        },
      }
    }
    const modelValue = (entry) => entry && entry.provider && entry.model
      ? entry.provider + SEP + entry.model
      : ''
    const parseModelValue = (value) => {
      const raw = asString(value)
      const at = raw.indexOf(SEP)
      if (at <= 0 || at === raw.length - 1) return null
      return { provider: raw.slice(0, at), model: raw.slice(at + 1) }
    }
    const entryLabel = (entry) => asString(entry?.label) || (asString(entry?.provider) + '/' + asString(entry?.model))

    function ModelGroup({ t, name, title, description, selection, catalog, onSelect }) {
      const current = modelValue(selection)
      const options = catalog.slice()
      if (current && !options.some((entry) => modelValue(entry) === current)) {
        options.unshift({
          provider: selection.provider,
          model: selection.model,
          label: selection.provider + '/' + selection.model + ' (' + t('current') + ')',
        })
      }
      return h('div', { style: S.group },
        h('h3', { style: S.groupTitle }, title),
        h('p', { style: S.desc }, description),
        h('div', { style: S.row },
          h('span', { style: S.label }, t('model')),
          h('select', {
            style: S.select,
            value: current,
            disabled: options.length === 0,
            onChange: (event) => onSelect(name, event.target.value),
          },
            h('option', { value: '', style: S.option }, t('select')),
            ...options.map((entry) => {
              const value = modelValue(entry)
              return h('option', { key: value, value, style: S.option }, entryLabel(entry))
            }),
          ),
        ),
        options.length === 0 ? h('p', { style: S.hint }, t('notFetched')) : null,
      )
    }

    function BridgeSection({ t }) {
      const [draft, setDraft] = React.useState(() => toDraft({}))
      const [status, setStatus] = React.useState('loading')
      const [catalog, setCatalog] = React.useState([])
      const [catalogStatus, setCatalogStatus] = React.useState('idle')
      const [catalogError, setCatalogError] = React.useState('')
      const [failures, setFailures] = React.useState([])
      const [saveState, setSaveState] = React.useState('')
      const aliveRef = React.useRef(true)

      React.useEffect(() => {
        aliveRef.current = true
        fetch('/tba-bridge/settings', { credentials: 'same-origin' })
          .then((response) => response.ok ? response.json() : Promise.reject(new Error(String(response.status))))
          .then((data) => {
            if (!aliveRef.current) return
            if (data && data.ok) { setDraft(toDraft(data.values)); setStatus('ready') }
            else setStatus('unavailable')
          })
          .catch(() => { if (aliveRef.current) setStatus('unavailable') })
        return () => { aliveRef.current = false }
      }, [])

      const fetchModels = () => {
        setCatalogStatus('loading')
        setCatalogError('')
        fetch('/tba-bridge/models', { credentials: 'same-origin' })
          .then((response) => response.ok ? response.json() : Promise.reject(new Error('HTTP ' + response.status)))
          .then((data) => {
            if (!aliveRef.current) return
            if (!data || !data.ok) throw new Error(asString(data?.error) || 'unknown')
            setCatalog(Array.isArray(data.models) ? data.models : [])
            setFailures(Array.isArray(data.failures) ? data.failures : [])
            setCatalogStatus('ready')
          })
          .catch((error) => {
            if (!aliveRef.current) return
            setCatalogError(asString(error?.message ?? error))
            setCatalogStatus('error')
          })
      }

      const selectModel = (name, raw) => {
        const selection = parseModelValue(raw)
        if (!selection) return
        setDraft((previous) => ({ ...previous, [name]: selection }))
        setSaveState('')
        fetch('/tba-bridge/settings', {
          method: 'POST',
          credentials: 'same-origin',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ [name]: selection }),
        })
          .then((response) => response.ok ? response.json() : Promise.reject(new Error(String(response.status))))
          .then((data) => {
            if (!aliveRef.current) return
            if (!data || !data.ok) throw new Error(asString(data?.error) || 'unknown')
            setSaveState('saved')
          })
          .catch(() => { if (aliveRef.current) setSaveState('saveFailed') })
      }

      return h('section', { style: S.section },
        h('h2', { style: S.title }, t('title')),
        h('div', { style: S.actions },
          h('button', {
            type: 'button', style: S.button, onClick: fetchModels,
            disabled: catalogStatus === 'loading',
          }, catalogStatus === 'loading' ? t('loadingModels') : t('fetchModels')),
          catalogStatus === 'ready' ? h('span', { style: S.note }, t('modelsReady') + catalog.length) : null,
        ),
        catalogStatus === 'error' ? h('p', { style: S.error }, t('modelFailed') + catalogError) : null,
        catalogStatus === 'ready' && catalog.length === 0 ? h('p', { style: S.note }, t('noModels')) : null,
        failures.length ? h('details', { style: S.failures },
          h('summary', null, t('failures')),
          ...failures.map((failure) => h('div', { key: failure.provider }, failure.provider + ': ' + failure.message)),
        ) : null,
        status === 'loading' ? h('p', { style: S.note }, t('loading')) : null,
        status === 'unavailable' ? h('p', { style: S.note }, t('unavailable')) : null,
        saveState === 'saved' ? h('p', { style: S.note }, t('saved')) : null,
        saveState === 'saveFailed' ? h('p', { style: S.error }, t('saveFailed')) : null,
        ModelGroup({ t, name: 'wakeModel', title: t('wake'), description: t('wakeDesc'), selection: draft.wakeModel, catalog, onSelect: selectModel }),
        ModelGroup({ t, name: 'dispatchModel', title: t('dispatch'), description: t('dispatchDesc'), selection: draft.dispatchModel, catalog, onSelect: selectModel }),
        ModelGroup({ t, name: 'localModel', title: t('local'), description: t('localDesc'), selection: draft.localModel, catalog, onSelect: selectModel }),
      )
    }

    return {
      inject: ['slots', 'locale'],
      apply(ctx) {
        ctx.effect(() => ctx.locale.register(NS, { zh, en }), 'dsh-tba-bridge: settings dictionaries')
        const t = ctx.locale.bind(NS)
        // 表单走 bridge 自有 /tba-bridge/settings + /tba-bridge/models；
        // DSH settings 是否服务本 entry 不影响这里显示和持久化。
        ctx.effect(() => ctx.slots.inject('settings.section', () => ctx.slots.register({
          // The shipped Agent presets page declares no child slot and SlotCore
          // rejects duplicate settings.section ids, so a bridge-owned page is
          // the only supported placement. order 21 puts it directly below
          // Agent presets (order 20) in the Settings nav.
          name: 'settings.section',
          id: 'tba-bridge',
          order: 21,
          label: () => t('nav'),
          locale: NS,
          inject: () => ({}),
        }, BridgeSection)), 'dsh-tba-bridge: settings section')
      },
    }
  },
})
