--- @since 25.5.31
--- eamm-tags.yazi — Integración de eamm-tags con Yazi (Familia Eamm Shell)
---
--- Funcionalidades:
---   1. Etiquetado por lotes (`plugin eamm-tags tag`)
---   2. Búsqueda interactiva con fzf (`plugin eamm-tags search`)
---   3. Consulta booleana libre (`plugin eamm-tags query`)
---   4. Vista grid en eamm-vium-vium (`plugin eamm-tags grid`)
---   5. Indexado rápido de carpeta actual (`plugin eamm-tags index`)
---   6. Linemode `tags` (`m t`) + indicador en Status bar con 1 consulta TSV por carpeta
---   7. Sincronización automática DDS en eventos `rename` y `move`

local M = {}

-- =========================================================
-- Estado compartido (contexto síncrono)
-- =========================================================

local get_state = ya.sync(function()
	M.opts = M.opts or {}
	M.cache = M.cache or {}
	return {
		bin = M.opts.bin or "eamm-tags",
		vium_bin = M.opts.vium_bin or "eamm-vium-vium",
		max_tags = M.opts.max_tags or 3,
		sync_rename = M.opts.sync_rename ~= false,
	}
end)

local get_cwd = ya.sync(function()
	return tostring(cx.active.current.cwd)
end)

local function item_to_path(item)
	if not item then
		return nil
	end
	if type(item) == "string" then
		return item
	end
	local ok_path, p = pcall(function()
		return item.path
	end)
	if ok_path and p then
		return tostring(p)
	end
	local ok_url, u = pcall(function()
		return item.url
	end)
	if ok_url and u then
		return tostring(u)
	end
	return tostring(item)
end

local get_targets = ya.sync(function()
	local tab = cx.active
	local files = {}
	for _, item in pairs(tab.selected) do
		local p = item_to_path(item)
		if p and p ~= "" then
			files[#files + 1] = p
		end
	end
	if #files == 0 then
		local h = tab.current.hovered
		local p = item_to_path(h)
		if p and p ~= "" then
			files[1] = p
		end
	end
	return files
end)

local set_dir_cache = ya.sync(function(_, dir, map)
	M.cache = M.cache or {}
	M.cache[dir] = map
	if ui and ui.render then
		ui.render()
	elseif ya and ya.render then
		ya.render()
	end
end)

local function hide_ui()
	if ui and ui.hide then
		return ui.hide()
	elseif ya and ya.hide then
		return ya.hide()
	end
	return nil
end

local function get_file_tags(dir, name)
	if not M.cache then
		return nil
	end
	local dir_map = M.cache[dir]
	if not dir_map then
		return nil
	end
	return dir_map[name]
end

-- =========================================================
-- Utilidades
-- =========================================================

local function notify(title, content, level)
	ya.notify {
		title = title,
		content = content,
		timeout = 3,
		level = level or "info",
	}
end

local function trim(s)
	return (s:gsub("^%s+", ""):gsub("%s+$", ""))
end

local function split_ws(s)
	local out = {}
	for tok in s:gmatch("%S+") do
		out[#out + 1] = tok
	end
	return out
end

local function shell_quote(s)
	return "'" .. s:gsub("'", "'\\''") .. "'"
end

local function parse_list_dir_tsv(stdout)
	local map = {}
	for line in stdout:gmatch("[^\r\n]+") do
		local name, tags_csv = line:match("^(.-)\t(.*)$")
		if name and tags_csv and tags_csv ~= "" then
			local list = {}
			for tag in tags_csv:gmatch("[^,]+") do
				list[#list + 1] = tag
			end
			if #list > 0 then
				map[name] = list
			end
		end
	end
	return map
end

local function refresh_dir(bin, dir)
	if not dir or dir == "" then
		return
	end
	local output, err = Command(bin):arg("list-dir"):arg(dir):output()
	if not output or not output.status.success then
		if err then
			ya.dbg("eamm-tags list-dir error: " .. tostring(err))
		end
		return
	end
	local map = parse_list_dir_tsv(output.stdout or "")
	set_dir_cache(dir, map)
end

local function run_mv(bin, from_path, to_path)
	if not from_path or not to_path or from_path == to_path then
		return
	end
	local output = Command(bin):arg("mv"):arg("--quiet"):arg(from_path):arg(to_path):output()
	if output and not output.status.success then
		ya.dbg("eamm-tags mv stderr: " .. tostring(output.stderr))
	end
end

local function pick_from_paths(paths, prompt)
	if #paths == 0 then
		notify("eamm-tags", "Sin resultados para la consulta", "warn")
		return nil
	end
	if #paths == 1 then
		return paths[1]
	end

	local permit = hide_ui()
	local child, err = Command("fzf")
		:arg("--prompt=" .. (prompt or "eamm-tags> "))
		:arg("--height=100%")
		:arg("--layout=reverse")
		:arg("--border=sharp")
		:stdin(Command.PIPED)
		:stdout(Command.PIPED)
		:stderr(Command.INHERIT)
		:spawn()

	if not child then
		if permit then
			permit:drop()
		end
		notify("eamm-tags", "No se pudo iniciar fzf: " .. tostring(err), "error")
		return nil
	end

	child:write_all(table.concat(paths, "\n") .. "\n")
	child:flush()

	local output, wait_err = child:wait_with_output()
	if permit then
		permit:drop()
	end

	if not output or not output.status.success then
		if wait_err then
			notify("eamm-tags", "Error ejecutando fzf: " .. tostring(wait_err), "error")
		end
		return nil
	end

	local chosen = trim(output.stdout or "")
	if chosen == "" then
		return nil
	end
	return chosen
end

-- =========================================================
-- Acciones invocables desde keymap (`plugin eamm-tags <accion>`)
-- =========================================================

local function action_tag(cfg)
	ya.emit("escape", { visual = true })
	local targets = get_targets()
	if #targets == 0 then
		notify("eamm-tags", "No hay archivos seleccionados", "warn")
		return
	end

	local value, event = ya.input {
		title = string.format("eamm-tags (%d archivo%s) [+tag -tag]:", #targets, #targets == 1 and "" or "s"),
		pos = { "top-center", y = 3, w = 58 },
	}
	if event ~= 1 then
		return
	end

	local mods = split_ws(value or "")
	if #mods == 0 then
		return
	end

	local cmd = Command(cfg.bin):arg("tag")
	for _, m in ipairs(mods) do
		cmd = cmd:arg(m)
	end
	cmd = cmd:arg("--")
	for _, f in ipairs(targets) do
		cmd = cmd:arg(f)
	end

	local output, err = cmd:output()
	if not output then
		notify("eamm-tags", "No se pudo ejecutar " .. cfg.bin .. ": " .. tostring(err), "error")
		return
	end

	if not output.status.success then
		notify("eamm-tags", trim(output.stderr or "Error al etiquetar"), "error")
		return
	end

	notify("eamm-tags", trim(output.stdout or "Etiquetas aplicadas"), "info")
	refresh_dir(cfg.bin, get_cwd())
end

local function action_search(cfg)
	local tags_out, err = Command(cfg.bin):arg("tags"):arg("--flat"):arg("--hierarchy"):output()
	if not tags_out then
		notify("eamm-tags", "No se pudo ejecutar " .. cfg.bin .. ": " .. tostring(err), "error")
		return
	end
	if not tags_out.status.success then
		notify("eamm-tags", trim(tags_out.stderr or "Error al listar tags"), "error")
		return
	end

	local raw_tags = trim(tags_out.stdout or "")
	if raw_tags == "" then
		notify("eamm-tags", "No hay etiquetas registradas todavía", "warn")
		return
	end

	local permit = hide_ui()
	local qbin = shell_quote(cfg.bin)
	local preview_cmd = qbin .. " q {1} | head -n 40"
	local drill_cmd = qbin .. " tags --flat --hierarchy --prefix {1}"
	local reset_cmd = qbin .. " tags --flat --hierarchy"
	local child, spawn_err = Command("fzf")
		:arg("--multi")
		:arg("--prompt=tags> ")
		:arg("--header=Tab: multi · Ctrl-l: subtags · Ctrl-h: todos · Enter: buscar")
		:arg("--delimiter=\t")
		:arg("--with-nth=1,2")
		:arg("--height=100%")
		:arg("--layout=reverse")
		:arg("--border=sharp")
		:arg("--bind=ctrl-l:reload(" .. drill_cmd .. ")")
		:arg("--bind=ctrl-h:reload(" .. reset_cmd .. ")")
		:arg("--preview=" .. preview_cmd)
		:stdin(Command.PIPED)
		:stdout(Command.PIPED)
		:stderr(Command.INHERIT)
		:spawn()

	if not child then
		if permit then
			permit:drop()
		end
		notify("eamm-tags", "No se pudo iniciar fzf: " .. tostring(spawn_err), "error")
		return
	end

	child:write_all(raw_tags .. "\n")
	child:flush()

	local fzf_out = child:wait_with_output()
	if permit then
		permit:drop()
	end

	if not fzf_out or not fzf_out.status.success then
		return
	end

	local selected_tags = {}
	for line in (fzf_out.stdout or ""):gmatch("[^\r\n]+") do
		local tag = line:match("^([^\t]+)")
		if tag and tag ~= "" then
			selected_tags[#selected_tags + 1] = tag
		end
	end
	if #selected_tags == 0 then
		return
	end

	local expr = table.concat(selected_tags, " AND ")
	local q_out = Command(cfg.bin):arg("q"):arg(expr):output()
	if not q_out or not q_out.status.success then
		notify("eamm-tags", trim(q_out and q_out.stderr or "Error en consulta"), "error")
		return
	end

	local paths = {}
	for line in (q_out.stdout or ""):gmatch("[^\r\n]+") do
		if line ~= "" then
			paths[#paths + 1] = line
		end
	end

	local chosen = pick_from_paths(paths, expr .. "> ")
	if chosen then
		ya.emit("reveal", { chosen })
	end
end

local function action_query(cfg)
	local expr, event = ya.input {
		title = "eamm-tags query (ej. viajes/peru AND NOT wip):",
		pos = { "top-center", y = 3, w = 62 },
	}
	if event ~= 1 then
		return
	end

	expr = trim(expr or "")
	local q_out, err = Command(cfg.bin):arg("q"):arg(expr):output()
	if not q_out then
		notify("eamm-tags", "No se pudo ejecutar " .. cfg.bin .. ": " .. tostring(err), "error")
		return
	end
	if not q_out.status.success then
		notify("eamm-tags", trim(q_out.stderr or "Error de sintaxis en consulta"), "error")
		return
	end

	local paths = {}
	for line in (q_out.stdout or ""):gmatch("[^\r\n]+") do
		if line ~= "" then
			paths[#paths + 1] = line
		end
	end

	local chosen = pick_from_paths(paths, (expr ~= "" and expr or "all") .. "> ")
	if chosen then
		ya.emit("reveal", { chosen })
	end
end

local function action_grid(cfg)
	local expr, event = ya.input {
		title = "eamm-tags grid (vacío = carpeta actual):",
		pos = { "top-center", y = 3, w = 56 },
	}
	if event ~= 1 then
		return
	end

	expr = trim(expr or "")
	local payload = ""
	if expr ~= "" then
		local q_out = Command(cfg.bin):arg("q"):arg(expr):arg("--json"):output()
		if not q_out or not q_out.status.success then
			notify("eamm-tags", trim(q_out and q_out.stderr or "Error en consulta"), "error")
			return
		end
		payload = q_out.stdout or ""
		if trim(payload) == "" or trim(payload) == "[]" then
			notify("eamm-tags", "Sin resultados para abrir en grid", "warn")
			return
		end
	else
		local cwd = get_cwd()
		local q_out = Command(cfg.bin):arg("q"):arg("path:" .. cwd):arg("--json"):output()
		if q_out and q_out.status.success and trim(q_out.stdout or "") ~= "[]" then
			payload = q_out.stdout
		else
			-- Fallback: abre la carpeta actual directamente en eamm-vium-vium
			local out = Command(cfg.vium_bin):arg("--pick"):arg(cwd):output()
			if out and out.status.success then
				local chosen = trim(out.stdout or "")
				if chosen ~= "" then
					ya.emit("reveal", { chosen })
				end
			end
			return
		end
	end

	local child, err = Command(cfg.vium_bin)
		:arg("--stdin")
		:arg("--pick")
		:stdin(Command.PIPED)
		:stdout(Command.PIPED)
		:spawn()

	if not child then
		notify("eamm-tags", "No se pudo lanzar " .. cfg.vium_bin .. ": " .. tostring(err), "error")
		return
	end

	child:write_all(payload)
	child:flush()

	local out = child:wait_with_output()
	if out and out.status.success then
		local chosen = trim(out.stdout or "")
		if chosen ~= "" then
			ya.emit("reveal", { chosen })
		end
	end
end

local function action_index(cfg)
	local cwd = get_cwd()
	notify("eamm-tags", "Indexando " .. cwd .. "...", "info")
	local output, err = Command(cfg.bin):arg("index"):arg(cwd):output()
	if not output then
		notify("eamm-tags", "No se pudo ejecutar " .. cfg.bin .. ": " .. tostring(err), "error")
		return
	end
	if not output.status.success then
		notify("eamm-tags", trim(output.stderr or "Error al indexar"), "error")
		return
	end
	notify("eamm-tags", trim(output.stdout or "Indexado completado"), "info")
	refresh_dir(cfg.bin, cwd)
end

-- =========================================================
-- Setup (contexto síncrono: Linemode, Status bar y DDS hooks)
-- =========================================================

function M:setup(opts)
	opts = opts or {}
	self.opts = opts
	self.cache = self.cache or {}

	local max_tags = opts.max_tags or 3
	local show_status = opts.show_status ~= false
	local sync_rename = opts.sync_rename ~= false

	-- 1. Linemode dedicado: `linemode tags` (activable con `m t`)
	function Linemode:tags()
		local url = self._file.url
		local parent = url.parent and tostring(url.parent) or ""
		local name = self._file.name
		local tags = get_file_tags(parent, name)
		if not tags or #tags == 0 then
			return ""
		end

		local shown = {}
		local limit = math.min(#tags, max_tags)
		for i = 1, limit do
			shown[i] = "#" .. tags[i]
		end
		local text = table.concat(shown, " ")
		if #tags > max_tags then
			text = text .. string.format(" +%d", #tags - max_tags)
		end
		return ui.Line { ui.Span(text):fg("#89b4fa") }
	end

	-- 2. Indicador discreto en barra de estado para el archivo bajo el cursor
	if show_status then
		Status:children_add(function()
			local h = cx.active.current.hovered
			if not h then
				return ""
			end
			local parent = h.url.parent and tostring(h.url.parent) or ""
			local tags = get_file_tags(parent, h.name)
			if not tags or #tags == 0 then
				return ""
			end
			local formatted = {}
			for i, t in ipairs(tags) do
				formatted[i] = "#" .. t
			end
			return ui.Line {
				ui.Span(" │ "):fg("#45475a"),
				ui.Span(table.concat(formatted, " ")):fg("#a6e3a1"),
			}
		end, 3400, Status.LEFT)
	end

	-- 3. Refresco automático al cambiar de directorio
	ps.sub("cd", function()
		ya.emit("plugin", { "eamm-tags", "refresh" })
	end)

	-- 4. Sincronización DDS en tiempo real al renombrar o mover archivos/carpetas
	if sync_rename then
		ps.sub("rename", function(body)
			if body and body.from and body.to then
				ya.emit("plugin", {
					"eamm-tags",
					"mv",
					tostring(body.from),
					tostring(body.to),
				})
			end
		end)

		ps.sub("move", function(body)
			if body and body.items then
				for _, item in ipairs(body.items) do
					if item.from and item.to then
						ya.emit("plugin", {
							"eamm-tags",
							"mv",
							tostring(item.from),
							tostring(item.to),
						})
					end
				end
			end
		end)
	end
end

-- =========================================================
-- Punto de entrada asíncrono
-- =========================================================

function M:entry(job)
	local cfg = get_state()
	local action = job.args[1] or "tag"

	if action == "tag" then
		action_tag(cfg)
	elseif action == "search" then
		action_search(cfg)
	elseif action == "query" then
		action_query(cfg)
	elseif action == "grid" then
		action_grid(cfg)
	elseif action == "index" then
		action_index(cfg)
	elseif action == "refresh" then
		refresh_dir(cfg.bin, get_cwd())
	elseif action == "mv" then
		run_mv(cfg.bin, job.args[2], job.args[3])
		refresh_dir(cfg.bin, get_cwd())
	else
		notify("eamm-tags", "Acción desconocida: " .. tostring(action), "error")
	end
end

return M
