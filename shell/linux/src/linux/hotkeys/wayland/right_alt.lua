-- Installed only while Onda owns Alt_R through xx-hotkey-v1. A reload
-- replaces this Lua state. Remove only our own handles on normal shutdown.
local owner = { id = "@ID@" }
local function emit(edge)
  hl.dispatch(hl.dsp.event(owner.id .. edge))
end

function owner.remove()
  if owner.keys then owner.keys:remove() end
  owner.bind:remove()
  _G.onda_right_alt = nil
end

local function pressed()
  -- The binding matches the keysym. Check the physical key too, so its
  -- release can be paired even if the layout changes during the hold.
  if owner.keys or not hl.is_key_down(108) then return end
  local alive = io.open("/proc/@PID@/stat", "r")
  if not alive then
    owner.remove()
    return
  end
  alive:close()

  -- Observe only until release or the first chord. No key data leaves Lua.
  owner.keys = hl.on("input.keyboard.key", function(code, _, state)
    if code == 108 and state == 0 then
      emit("up")
    elseif code ~= 108 and state == 1 then
      emit("chord")
    else
      return
    end
    owner.keys:remove()
    owner.keys = nil
  end)
  if owner.keys then emit("down") end
end

owner.bind = hl.bind("Alt_R", pressed, {
  description = "Dictate with Onda", non_consuming = true,
})
if not owner.bind then return "binding unavailable" end
_G.onda_right_alt = owner
return "bound"
