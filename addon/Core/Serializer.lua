local ADDON_NAME, ns = ...

-- Bounded deterministic serialization. Every cap is a hard number shared with
-- the export pipeline; markers must stay visible when a cap trips.
local DEFAULT_MAX_DEPTH = 6
local DEFAULT_MAX_ENTRIES = 200
local DEFAULT_MAX_OUTPUT_BYTES = 44000
local STREAM_CHUNK_BYTES = 44000
local STREAM_YIELD_BYTES = 4096
local STREAM_MAX_DEPTH = 32
local STREAM_MAX_ENTRIES = 10000
local STREAM_MAX_OUTPUT_BYTES = 16 * 1024 * 1024

local function SafeString(value, includeType)
    local ok, text = pcall(tostring, value)
    if not ok or (issecretvalue and issecretvalue(text)) or type(text) ~= "string" then
        return "<" .. type(value) .. ">"
    end
    if includeType then return "<" .. type(value) .. ": " .. text .. ">" end
    return text
end

local function SortKey(value)
    if issecretvalue and issecretvalue(value) then
        return "0:<secret>"
    end

    local valueType = type(value)
    if valueType == "number" then
        return "1:" .. SafeString(value)
    elseif valueType == "string" then
        return "2:" .. value
    elseif valueType == "boolean" then
        return value and "3:1" or "3:0"
    end
    return "4:" .. valueType .. ":" .. SafeString(value)
end

local function Append(state, text)
    if state.truncated then
        return
    end

    if state.length + #text > state.maxOutputBytes then
        local marker = "\n... <output truncated>"
        local keep = state.maxOutputBytes - #marker
        local captured = table.concat(state.parts)
        if state.length >= keep then
            captured = ns.CaptureWriter.UTF8Prefix(captured, keep)
        else
            captured = captured .. ns.CaptureWriter.UTF8Prefix(text, keep - state.length)
        end
        state.parts = { captured .. marker }
        state.length = #state.parts[1]
        state.truncated = true
        state.incomplete = true
        return
    end

    state.parts[#state.parts + 1] = text
    state.length = state.length + #text
end

local function SerializeValue(value, state, depth, indent)
    if state.truncated then
        return
    end

    if issecretvalue and issecretvalue(value) then
        Append(state, "<secret>")
        return
    end

    local valueType = type(value)

    if valueType == "string" then
        Append(state, string.format("%q", value))
    elseif valueType == "number" or valueType == "boolean" or valueType == "nil" then
        Append(state, SafeString(value))
    elseif valueType ~= "table" then
        Append(state, SafeString(value, true))
    elseif state.seen[value] then
        Append(state, "<cycle>")
    elseif depth >= state.maxDepth then
        Append(state, "<max depth>")
        state.incomplete = true
    else
        state.seen[value] = true

        local keys = {}
        local secretKeyCount = 0
        for key in pairs(value) do
            if issecretvalue and issecretvalue(key) then
                secretKeyCount = secretKeyCount + 1
            else
                keys[#keys + 1] = key
            end
        end
        table.sort(keys, function(left, right)
            return SortKey(left) < SortKey(right)
        end)

        if #keys == 0 and secretKeyCount == 0 then
            Append(state, "{}")
        else
            Append(state, "{")
            local count = math.min(#keys, state.maxEntries)
            for index = 1, count do
                if state.truncated then break end
                local key = keys[index]
                Append(state, "\n" .. indent .. "  [")
                SerializeValue(key, state, depth + 1, indent .. "  ")
                Append(state, "] = ")
                SerializeValue(value[key], state, depth + 1, indent .. "  ")
                Append(state, ",")
            end
            if #keys > state.maxEntries then
                Append(state, "\n" .. indent .. "  ... <" .. (#keys - state.maxEntries) .. " entries omitted>")
                state.incomplete = true
            end
            if secretKeyCount > 0 then
                Append(state, "\n" .. indent .. "  ... <" .. secretKeyCount .. " secret keys omitted>")
            end
            Append(state, "\n" .. indent .. "}")
        end

        state.seen[value] = nil
    end
end

local function NewState()
    return {
        parts = {},
        length = 0,
        seen = {},
        truncated = false,
        incomplete = false,
        maxDepth = DEFAULT_MAX_DEPTH,
        maxEntries = DEFAULT_MAX_ENTRIES,
        maxOutputBytes = DEFAULT_MAX_OUTPUT_BYTES,
    }
end

local function Serialize(value)
    local state = NewState()
    SerializeValue(value, state, 0, "")
    return table.concat(state.parts), state.incomplete
end

local function SerializeValues(values)
    local state = NewState()
    for index = 1, values.n do
        if state.truncated then break end
        Append(state, (index == 1 and "" or "\n") .. "[" .. index .. "] = ")
        SerializeValue(values[index], state, 0, "")
    end
    return table.concat(state.parts)
end

local function CreateStreamCoroutine(value, streamState)
    return coroutine.create(function()
        local parts = {}
        local length = 0
        local emitted = 0
        local seen = {}
        local stopped = false

        local function Flush()
            if length == 0 then
                return
            end
            local text = table.concat(parts)
            parts = {}
            length = 0
            emitted = emitted + #text
            coroutine.yield(text)
        end

        local marker = "\n... <output limit reached>"
        local function Emit(text)
            if stopped then
                return false
            end

            local remaining = STREAM_MAX_OUTPUT_BYTES - emitted - length
            local overflow = #text > remaining
            local take = overflow and math.max(0, remaining - #marker) or #text
            local offset = 1
            while offset <= take do
                local count = math.min(STREAM_YIELD_BYTES - length, take - offset + 1)
                parts[#parts + 1] = text:sub(offset, offset + count - 1)
                length = length + count
                offset = offset + count
                -- Keep the last block until the following value is known to fit.
                if length == STREAM_YIELD_BYTES and emitted + length <= STREAM_MAX_OUTPUT_BYTES - #marker then
                    Flush()
                end
            end
            if overflow then
                local tail = table.concat(parts):sub(1, STREAM_MAX_OUTPUT_BYTES - emitted - #marker)
                parts = { tail, marker }
                length = #tail + #marker
                stopped, streamState.limited = true, true
            end
            return not stopped
        end

        local SerializeStreamValue
        SerializeStreamValue = function(current, depth, indent)
            if stopped then
                return
            elseif issecretvalue and issecretvalue(current) then
                Emit("<secret>")
                return
            end

            local valueType = type(current)
            if valueType == "string" then
                Emit(string.format("%q", current))
            elseif valueType == "number" or valueType == "boolean" or valueType == "nil" then
                Emit(SafeString(current))
            elseif valueType ~= "table" then
                Emit(SafeString(current, true))
            elseif seen[current] then
                Emit("<cycle>")
            elseif depth >= STREAM_MAX_DEPTH then
                Emit("<max depth>")
                streamState.limited = true
            else
                seen[current] = true
                local keys = {}
                local secretKeyCount = 0
                for key in pairs(current) do
                    if issecretvalue and issecretvalue(key) then
                        secretKeyCount = secretKeyCount + 1
                    else
                        keys[#keys + 1] = key
                    end
                end
                table.sort(keys, function(left, right)
                    return SortKey(left) < SortKey(right)
                end)

                if #keys == 0 and secretKeyCount == 0 then
                    Emit("{}")
                else
                    Emit("{")
                    local count = math.min(#keys, STREAM_MAX_ENTRIES)
                    for index = 1, count do
                        if stopped then
                            break
                        end
                        local key = keys[index]
                        Emit("\n" .. indent .. "  [")
                        SerializeStreamValue(key, depth + 1, indent .. "  ")
                        Emit("] = ")
                        SerializeStreamValue(current[key], depth + 1, indent .. "  ")
                        Emit(",")
                    end
                    if not stopped and #keys > STREAM_MAX_ENTRIES then
                        Emit("\n" .. indent .. "  ... <"
                            .. (#keys - STREAM_MAX_ENTRIES) .. " entries omitted>")
                        streamState.limited = true
                    end
                    if not stopped and secretKeyCount > 0 then
                        Emit("\n" .. indent .. "  ... <"
                            .. secretKeyCount .. " secret keys omitted>")
                    end
                    if not stopped then
                        Emit("\n" .. indent .. "}")
                    end
                end
                seen[current] = nil
            end
        end

        SerializeStreamValue(value, 0, "")
        Flush()
    end)
end

-- Coroutine-backed streaming variant: yields at least every 4096 bytes, hands
-- out chunks of at most 44000 bytes, and bounds growth at depth 32 / 10000
-- entries / 16 MB of total output with a visible "... <output limit reached>".
local function CreateStream(value)
    local state = { limited = false }
    local thread = CreateStreamCoroutine(value, state)
    local stream = {
        finished = false,
        pending = "",
        state = state,
    }

    function stream:ReadChunk(maxBytes)
        maxBytes = math.min(STREAM_CHUNK_BYTES, math.max(1, math.floor(tonumber(maxBytes) or STREAM_CHUNK_BYTES)))
        local output = {}
        local outputLength = 0

        while outputLength < maxBytes and (self.pending ~= "" or not self.finished) do
            if self.pending == "" then
                local succeeded, segment = coroutine.resume(thread)
                if not succeeded then
                    self.finished = true
                    self.state.limited = true
                    -- An error may itself have a failing __tostring. Keep this
                    -- error outlet passive so callers receive the partial text
                    -- and limited state instead of a second escaping error.
                    local formatted, message = false, nil
                    if not (issecretvalue and issecretvalue(segment)) then
                        formatted, message = pcall(tostring, segment)
                    end
                    self.errorMessage = formatted and type(message) == "string"
                        and not (issecretvalue and issecretvalue(message)) and message or "serialization_failed"
                    break
                elseif coroutine.status(thread) == "dead" then
                    self.finished = true
                    break
                end
                self.pending = segment or ""
            end

            if self.pending ~= "" then
                local take = math.min(#self.pending, maxBytes - outputLength)
                output[#output + 1] = self.pending:sub(1, take)
                self.pending = self.pending:sub(take + 1)
                outputLength = outputLength + take
            end
        end

        return table.concat(output), self.finished and self.pending == ""
    end

    function stream:IsFinished()
        return self.finished and self.pending == ""
    end

    function stream:WasLimited()
        return self.state.limited
    end

    return stream
end

local function SerializeForExport(value)
    local stream = CreateStream(value)
    local parts = {}
    repeat
        local chunk = stream:ReadChunk()
        if chunk ~= "" then
            parts[#parts + 1] = chunk
        end
    until stream:IsFinished()
    if stream.errorMessage then
        error(stream.errorMessage, 0)
    end
    return table.concat(parts), stream:WasLimited(), stream.errorMessage
end

ns.Serializer = {
    Serialize = Serialize,
    SerializeValues = SerializeValues,
    CreateStream = CreateStream,
    SerializeForExport = SerializeForExport,
}
