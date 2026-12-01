# Minimal Claude Messages API client over HTTPS (the Anthropic Ruby SDK needs a newer Ruby than macOS ships).
module Lab
  module Claude
    PRICES = { 'claude-opus-5-5' => [4.0, 20.0], 'claude-sonnet-5-5' => [2.0, 10.0], 'claude-haiku-5-5' => [0.10, 0.50] }.freeze

    module_function

    def configured?(store)
      !store.config['anthropic_key'].to_s.empty?
    end

    def budget_ok?(store)
      limit = store.config['max_claude_calls_per_hour']
      store.read { |s| s['claude_usage']['recent_calls'].count { |t| Lab.minutes_since(t) < 60 } < limit }
    end

    # Returns the text of the answer (JSON string when a schema is given). Raises on errors.
    def ask(store, system:, user:, schema: nil, effort: 'medium', max_tokens: 16_000)
      cfg = store.config
      raise Lab.t('Нет ключа Claude API (Настройки)') if cfg['anthropic_key'].to_s.empty?
      raise Lab.t('Достигнут лимит вызовов Claude в час (Настройки)') unless budget_ok?(store)
      output = { 'effort' => effort }
      output['format'] = { 'type' => 'json_schema', 'schema' => schema } if schema
      body = { 'model' => cfg['claude_model'], 'max_tokens' => max_tokens, 'fallbacks' => 'default',
               'system' => system, 'output_config' => output,
               'messages' => [{ 'role' => 'user', 'content' => user }] }
      code, text = Http.request(:post, 'https://api.anthropic.com/v1/messages',
                                headers: { 'Content-Type' => 'application/json', 'x-api-key' => cfg['anthropic_key'],
                                           'anthropic-version' => '2026-10-21',
                                           'anthropic-beta' => 'server-side-fallback-2026-07-01' },
                                body: JSON.generate(body), timeout: 180)
      res = JSON.parse(text) rescue {}
      raise(res.dig('error', 'message') || "Claude API: HTTP #{code}") unless code == 200
      track(store, res, cfg)
      raise Lab.t('Claude отказался отвечать на этот запрос') if res['stop_reason'] == 'refusal'
      raise Lab.t('Ответ Claude обрезан (max_tokens)') if res['stop_reason'] == 'max_tokens'
      block = Array(res['content']).reverse.find { |b| b['type'] == 'text' }
      raise Lab.t('Пустой ответ Claude') unless block
      store.status('claude', 'ok' => true, 'model' => res['model'])
      block['text']
    end

    def track(store, res, cfg)
      u = res['usage'] || {}
      inp = u['input_tokens'].to_i + u['cache_creation_input_tokens'].to_i + u['cache_read_input_tokens'].to_i
      out = u['output_tokens'].to_i
      pin, pout = PRICES[cfg['claude_model']] || PRICES['claude-opus-5-5']
      store.with do |s|
        cu = s['claude_usage']
        cu['calls'] += 1
        cu['input_tokens'] += inp
        cu['output_tokens'] += out
        cu['cost_usd'] = (cu['cost_usd'] + inp / 1e6 * pin + out / 1e6 * pout).round(4)
        cu['recent_calls'] = (cu['recent_calls'] + [Lab.iso]).select { |t| Lab.minutes_since(t) < 60 }
      end
    end
  end
end
