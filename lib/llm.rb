# Which AI analyses news and transactions:
#   'local'  - a free open model running on this Mac through Ollama (http://127.0.0.1:11434)
#   'claude' - Claude API (paid, needs a key)
#   'rules'  - no AI, keyword rules only
require_relative 'claude'

module Lab
  module LLM
    OLLAMA = 'http://127.0.0.1:11434'

    module_function

    def engine(store)
      store.config['ai_engine']
    end

    def local?(store)
      engine(store) == 'local'
    end

    # Can we ask the selected AI right now?
    def available?(store)
      case engine(store)
      when 'claude' then Claude.configured?(store) && Claude.budget_ok?(store)
      when 'local' then local_ready?(store)
      else false
      end
    end

    def local_ready?(store)
      @checked_at ||= Time.at(0)
      if Time.now - @checked_at > 60
        @checked_at = Time.now
        code, d = Http.get_json("#{OLLAMA}/api/tags")
        names = code == 200 && d.is_a?(Hash) ? Array(d['models']).map { |m| m['name'] } : []
        model = store.config['local_model']
        @local_ok = names.any? { |n| n == model || n == "#{model}:latest" }
        @local_error = if code != 200 then Lab.t('Ollama не запущена')
                       elsif !@local_ok then Lab.t('Модель {m} ещё не скачана', m: model)
                       end
        # The local model works the GPU hard: on a low battery pause it and use the simple rules.
        bat = battery
        min = store.config['ai_min_battery'].to_i
        if @local_ok && bat && !bat[:charging] && bat[:percent] < min
          @local_ok = false
          @local_error = Lab.t('Батарея {p}% — анализ ИИ на паузе до {m}% или зарядки', p: bat[:percent], m: min)
        end
      end
      @local_ok
    rescue StandardError
      @local_ok = false
      @local_error = Lab.t('Ollama не запущена')
      false
    end

    def local_error
      @local_error
    end

    # => { percent: Integer, charging: bool } or nil on a Mac without a battery
    def battery
      out = `pmset -g batt 2>/dev/null`
      pct = out[/(\d+)%/, 1]
      return nil unless pct
      { percent: pct.to_i, charging: out.include?("'AC Power'") }
    rescue StandardError
      nil
    end

    # Same contract as Claude.ask: returns text (JSON text when a schema is given); raises on errors.
    def ask(store, system:, user:, schema: nil, effort: 'medium', max_tokens: 16_000)
      return Claude.ask(store, system: system, user: user, schema: schema, effort: effort, max_tokens: max_tokens) if engine(store) == 'claude'
      raise Lab.t('Анализ ИИ выключен (Настройки)') unless local?(store)

      body = {
        'model' => store.config['local_model'], 'stream' => false,
        'messages' => [{ 'role' => 'system', 'content' => system }, { 'role' => 'user', 'content' => user }],
        'options' => { 'temperature' => 0.2, 'num_ctx' => (schema ? 6144 : 16_384), 'num_predict' => [max_tokens, 4096].min }
      }
      body['format'] = schema if schema # Ollama constrains the output to this JSON schema
      started = Time.now
      code, text = Http.request(:post, "#{OLLAMA}/api/chat", headers: { 'Content-Type' => 'application/json' },
                                                             body: JSON.generate(body), timeout: 600)
      res = JSON.parse(text) rescue {}
      raise(res['error'] || Lab.t('Ollama не отвечает')) unless code == 200
      content = res.dig('message', 'content').to_s
      raise Lab.t('Пустой ответ локальной модели') if content.strip.empty?
      store.with do |s|
        u = (s['local_usage'] ||= { 'calls' => 0, 'seconds' => 0.0 })
        u['calls'] += 1
        u['seconds'] = (u['seconds'] + (Time.now - started)).round(1)
      end
      store.status('ai', 'ok' => true, 'engine' => 'local')
      content
    end
  end
end
