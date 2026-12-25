# Password reset email configuration

Set these environment variables on the Nabibia One API service:
- RESEND_API_KEY: Resend API key (keep secret; never commit it).
- RESEND_FROM_EMAIL: no-reply@nabibia.co.ke
- APP_BASE_URL: public URL of the Nabibia One web app, without a trailing slash.

Verify nabibia.co.ke in Resend and authorize the sender address before sending email.
