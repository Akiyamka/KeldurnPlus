//! An addon skin over the stock `MoneyInputFrameTemplate`: pfUI's `SkinMoneyInputFrame`
//! (`api/ui-widgets.lua`) finds each box's coin icon with `GetNoNameObject` (`api/api.lua`),
//! which skips a texture whose path lacks the pattern but takes one with no path at all. An
//! EditBox's ctor regions come first in `GetRegions`, so they must answer a path.

use benilla_ui::script::UiScript;

use super::test_ui::load_ui as load_xml;

#[test]
fn a_pfui_style_money_skin_finds_the_coin_icons_and_keeps_three_boxes() {
    benilla_formats::wow_data_or_skip!();
    let s = UiScript::new().unwrap();
    for f in [
        "Interface\\FrameXML\\GlobalStrings.lua",
        "Interface\\FrameXML\\Fonts.xml",
        "Interface\\FrameXML\\BasicControls.xml",
        "Interface\\FrameXML\\LocaleProperties.lua",
        r"Interface\FrameXML\UIParent.xml",
        r"Interface\FrameXML\MoneyFrame.lua",
        r"Interface\FrameXML\MoneyFrame.xml",
        r"Interface\FrameXML\MoneyInputFrame.lua",
        r"Interface\FrameXML\MoneyInputFrame.xml",
        "Interface\\FrameXML\\GameTooltip.xml",
        "Interface\\FrameXML\\UIDropDownMenu.xml",
        r"Interface\FrameXML\UIPanelTemplates.lua",
        r"Interface\FrameXML\UIPanelTemplates.xml",
        r"Interface\FrameXML\OptionsFrameTemplates.xml",
        "Interface\\FrameXML\\CharacterFrameTemplates.xml",
        "Interface\\FrameXML\\StaticPopup.xml",
        "Interface\\AddOns\\Blizzard_AuctionUI\\Blizzard_AuctionUI.xml",
    ] {
        load_xml(&s, f);
    }
    let out: String = s
        .eval(
            r#"
      -- pfUI's GetNoNameObject (its Texture branch) and StripTextures, as shipped.
      local function GetNoNameObject(frame, objtype, layer, arg1)
        for _, object in ipairs({frame:GetRegions()}) do
          local check = true
          if object:GetObjectType() ~= objtype or (layer and object:GetDrawLayer() ~= layer) then
            check = false
          end
          if check and object.SetTexture and object:GetTexture() ~= "Interface\\BUTTONS\\WHITE8X8" then
            local texture = object:GetTexture()
            if texture and not string.find(texture, arg1, 1) then check = false end
            if check then return object end
          end
        end
      end
      local function StripTextures(frame, hide, layer)
        for _, v in ipairs({frame:GetRegions()}) do
          if v.SetTexture and (not layer or v:GetDrawLayer() == layer) then
            if hide then v:Hide() else v:SetTexture(nil) end
          end
        end
      end
      local out, prev = {}, nil
      for _, n in ipairs({"Gold", "Silver", "Copper"}) do
        local box = getglobal("StartPrice"..n)
        StripTextures(box, true, "BACKGROUND")
        if prev then box:ClearAllPoints() box:SetPoint("LEFT", prev, "RIGHT", 2, 0) end
        local icon = GetNoNameObject(box, "Texture", nil, "MoneyIcons")
        icon:Show()
        icon:ClearAllPoints()
        icon:SetPoint("LEFT", box, "RIGHT", 2, 0)
        prev = icon
        table.insert(out, n.."="..tostring(icon:GetTexture()).."@"..tostring(box:GetLeft()))
      end
      return table.concat(out, " ")
    "#,
        )
        .unwrap();
    assert!(s.errors().is_empty(), "{:?}", s.errors());
    let boxes: Vec<(&str, f32)> = out
        .split(' ')
        .map(|e| {
            let (tex, left) = e.split_once('@').unwrap();
            (tex, left.parse().unwrap_or(f32::NAN))
        })
        .collect();
    for (tex, _) in &boxes {
        assert!(tex.ends_with(r"Interface\MoneyFrame\UI-MoneyIcons"), "{out}");
    }
    assert!(
        boxes[0].1 < boxes[1].1 && boxes[1].1 < boxes[2].1,
        "gold, silver and copper laid out left to right: {out}"
    );
}
