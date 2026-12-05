# The sign-in pages of the autharie realm: a two-column layout, the form on
# the left and a product panel on the right, in the console's palette.
#
# FerrisKey only themes pages that have a block tree. A page without one falls
# back to FerrisKey's own screen and its hardcoded colours, and a theme cannot
# be activated until all 14 pages carry their required blocks. Login is
# written here. The other 13 pages in portal/pages/ are FerrisKey 0.12.0's
# presets with the card made transparent and the header aligned left.
#
# Images are data URIs: the portal CSP allows `img-src data:`, and the SVGs
# switch palette on their own with prefers-color-scheme.

locals {
  portal_logo = "data:image/svg+xml;base64,${filebase64("${path.module}/portal/logo.svg")}"
  portal_card = "data:image/svg+xml;base64,${filebase64("${path.module}/portal/instance-card.svg")}"

  portal_muted = "color-mix(in srgb, var(--fk-color-body-text) 68%, var(--fk-color-page-bg))"

  # FerrisKey gives the light palette to any block with its own background,
  # dark scheme or not, so the panel keeps the page background and only this
  # empty divider has a colour. It reads on both schemes.
  portal_divider = "rgba(128, 120, 140, 0.22)"

  portal_points = ["Managed FerrisKey", "Backups and upgrades handled", "MCP for your agents"]

  portal_preset_pages = toset([
    "register", "totp", "forgot_password", "reset_password", "magic_link_request",
    "magic_link_verify", "verify_email", "email_verified", "totp_setup",
    "device_verify", "device_verified", "consent", "account_chooser",
  ])
}

resource "ferriskey_portal_layout" "split" {
  realm = ferriskey_realm.autharie.name
  name  = "autharie-split"

  # Below 1024px the panel is hidden and the form takes the whole page.
  tree = jsonencode([{
    id     = "split-root"
    type   = "div"
    props  = { display = "flex", direction = "column" }
    styles = {}
    breakpoints = {
      lg = { display = "grid", templateColumns = "1fr 1px 1fr" }
    }
    children = [
      {
        id     = "split-form"
        type   = "div"
        props  = { display = "flex", direction = "column", padding = "32px 24px" }
        styles = {}
        breakpoints = {
          lg = { padding = "32px 48px" }
        }
        children = [
          {
            id       = "split-logo"
            type     = "image"
            props    = { src = local.portal_logo, alt = "Autharie", height = "30px", align = "left" }
            styles   = {}
            children = []
          },
          {
            id       = "split-page"
            type     = "page-content"
            props    = {}
            styles   = {}
            children = []
          },
          {
            id       = "split-secured"
            type     = "text"
            props    = { textAlign = "center", fontSize = "12px", color = local.portal_muted }
            styles   = {}
            children = []
            content  = "Secured by FerrisKey"
          },
        ]
      },
      {
        id       = "split-divider"
        type     = "div"
        props    = { display = "none", backgroundColor = local.portal_divider }
        styles   = {}
        children = []
        breakpoints = {
          lg = { display = "block" }
        }
      },
      {
        id     = "split-panel"
        type   = "div"
        props  = { display = "none", direction = "column", justifyContent = "center", padding = "48px 64px" }
        styles = {}
        breakpoints = {
          lg = { display = "flex" }
        }
        children = [{
          id     = "split-pitch"
          type   = "div"
          props  = { display = "flex", direction = "column", gap = "20px", maxWidth = "480px" }
          styles = {}
          children = [
            {
              id       = "split-heading"
              type     = "heading"
              props    = { level = "2", textAlign = "left", fontSize = "30px", fontWeight = "600" }
              styles   = {}
              children = []
              content  = "Identity for your products, without running the servers."
            },
            {
              id       = "split-lead"
              type     = "text"
              props    = { textAlign = "left", fontSize = "15px", lineHeight = "1.55", color = local.portal_muted }
              styles   = {}
              children = []
              content  = "Managed FerrisKey instances with upgrades, backups and monitoring, on our cloud or yours."
            },
            {
              id       = "split-card"
              type     = "image"
              props    = { src = local.portal_card, alt = "", width = "100%", align = "left" }
              styles   = {}
              children = []
            },
            {
              id     = "split-points"
              type   = "div"
              props  = { display = "flex", direction = "row", wrap = "wrap", gap = "8px 22px" }
              styles = {}
              children = [for i, point in local.portal_points : {
                id     = "split-point-${i}"
                type   = "div"
                props  = { display = "flex", direction = "row", alignItems = "center", gap = "8px" }
                styles = {}
                children = [
                  {
                    id       = "split-point-${i}-dot"
                    type     = "div"
                    props    = { width = "6px", height = "6px", borderRadius = "50%", backgroundColor = "var(--fk-color-primary-button)" }
                    styles   = {}
                    children = []
                  },
                  {
                    id       = "split-point-${i}-text"
                    type     = "text"
                    props    = { fontSize = "13px", color = local.portal_muted }
                    styles   = {}
                    children = []
                    content  = point
                  },
                ]
              }]
            },
          ]
        }]
      },
    ]
  }])
}

resource "ferriskey_portal_theme" "autharie" {
  realm     = ferriskey_realm.autharie.name
  name      = "autharie"
  layout_id = ferriskey_portal_layout.split.layout_id

  config = jsonencode({
    colors = {
      primaryButton             = "#5b3ce6"
      primaryButtonLabel        = "#ffffff"
      secondaryButton           = "#ffffff"
      secondaryButtonLabel      = "#221f27"
      socialButtonBackground    = "#ffffff"
      socialButtonLabel         = "#221f27"
      socialButtonBorder        = "#e2dfe6"
      magicLinkButtonBackground = "#ffffff"
      magicLinkButtonLabel      = "#221f27"
      magicLinkButtonBorder     = "#e2dfe6"
      passkeyButtonBackground   = "#ffffff"
      passkeyButtonLabel        = "#221f27"
      passkeyButtonBorder       = "#e2dfe6"
      widgetBackground          = "#ffffff"
      pageBackground            = "#ffffff"
      bodyText                  = "#221f27"
      links                     = "#5b3ce6"
      error                     = "#d9472b"
    }
    darkColors = {
      primaryButton             = "#6e50f2"
      primaryButtonLabel        = "#ffffff"
      secondaryButton           = "#1c1b1e"
      secondaryButtonLabel      = "#f4f2f7"
      socialButtonBackground    = "#1c1b1e"
      socialButtonLabel         = "#f4f2f7"
      socialButtonBorder        = "#3e3a42"
      magicLinkButtonBackground = "#1c1b1e"
      magicLinkButtonLabel      = "#f4f2f7"
      magicLinkButtonBorder     = "#3e3a42"
      passkeyButtonBackground   = "#1c1b1e"
      passkeyButtonLabel        = "#f4f2f7"
      passkeyButtonBorder       = "#3e3a42"
      widgetBackground          = "#1c1b1e"
      pageBackground            = "#0a090b"
      bodyText                  = "#f4f2f7"
      links                     = "#a893ff"
      error                     = "#ff7a5e"
    }
    borders = {
      buttonRadius = 6
      inputRadius  = 6
      widgetRadius = 8
      widgetShadow = "small"
    }
  })
}

resource "ferriskey_portal_theme_page" "login" {
  realm     = ferriskey_realm.autharie.name
  theme_id  = ferriskey_portal_theme.autharie.theme_id
  page_type = "login"

  # Registration is off in this realm and it has no identity provider, so
  # register_link and identity_providers render nothing; identity_providers
  # stays because FerrisKey requires it on the login page.
  tree = jsonencode([{
    id     = "login-card"
    type   = "card"
    props  = { maxWidth = "360px", align = "center", backgroundColor = "transparent", boxShadow = "none", borderColor = "transparent", padding = "0", gap = "20px" }
    styles = {}
    children = [
      {
        id     = "login-header"
        type   = "card-header"
        props  = { textAlign = "left", gap = "4px" }
        styles = {}
        children = [
          {
            id       = "login-title"
            type     = "heading"
            props    = { level = "1", textAlign = "left", fontSize = "22px", fontWeight = "600" }
            styles   = {}
            children = []
            content  = "Sign in to Autharie"
          },
          {
            id       = "login-intro"
            type     = "text"
            props    = { textAlign = "left", fontSize = "14px", color = local.portal_muted }
            styles   = {}
            children = []
            content  = "Use your Autharie account."
          },
        ]
      },
      {
        id     = "login-body"
        type   = "card-content"
        props  = { gap = "12px" }
        styles = {}
        children = [
          { id = "login-error", type = "form_error_banner", props = { variant = "destructive" }, styles = {}, children = [] },
          { id = "login-email", type = "email_input", props = { label = "Email", placeholder = "", type = "text", name = "email" }, styles = {}, children = [] },
          { id = "login-forgot", type = "forgot_password_link", props = { textAlign = "right", fontSize = "13px" }, styles = {}, children = [], content = "Forgot password?" },
          { id = "login-password", type = "password_input", props = { label = "Password", placeholder = "", type = "password", name = "password" }, styles = {}, children = [] },
          { id = "login-submit", type = "submit_button", props = { variant = "primary", fullWidth = "true", submit = "true", align = "center" }, styles = {}, children = [], content = "Sign in" },
          { id = "login-providers", type = "identity_providers", props = { separatorLabel = "Or continue with", buttonLabel = "Continue with" }, styles = {}, children = [] },
          {
            id       = "login-invite"
            type     = "text"
            props    = { textAlign = "center", fontSize = "13px", color = local.portal_muted }
            styles   = {}
            children = []
            content  = "No account yet? Ask an owner of your organisation for an invitation."
          },
        ]
      },
    ]
  }])
}

resource "ferriskey_portal_theme_page" "preset" {
  for_each = local.portal_preset_pages

  realm     = ferriskey_realm.autharie.name
  theme_id  = ferriskey_portal_theme.autharie.theme_id
  page_type = each.key
  tree      = file("${path.module}/portal/pages/${each.key}.json")
}

resource "ferriskey_portal_active_theme" "autharie" {
  realm    = ferriskey_realm.autharie.name
  theme_id = ferriskey_portal_theme.autharie.theme_id

  depends_on = [
    ferriskey_portal_theme_page.login,
    ferriskey_portal_theme_page.preset,
  ]
}
