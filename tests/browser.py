"""Clicks through a day in a real browser on a throwaway database. From the project root:
   (cd frontend && npm run build) && (cd backend && cargo build) && python3 tests/browser.py
Needs: pip install playwright && playwright install chromium (or set CHROMIUM=/path/to/chrome)."""
import os, subprocess, tempfile, shutil, time, urllib.request
from playwright.sync_api import sync_playwright, expect

root = os.getcwd()
work = tempfile.mkdtemp()
os.makedirs(work + "/backend")
shutil.copytree(root + "/frontend/dist", work + "/frontend/dist")
env = {k: v for k, v in os.environ.items() if not k.startswith(("MPESA_", "PRINTER_"))}
env.update(ADMIN_PASSWORD="test-pass-123", BIND="127.0.0.1:8098", BACKUP_DIR=work + "/backups")
server = subprocess.Popen([root + "/backend/target/debug/supermarket-erp"], cwd=work + "/backend", env=env)
shots = os.environ.get("SHOTS", work)
try:
    for _ in range(50):
        try:
            urllib.request.urlopen("http://127.0.0.1:8098/api/health", timeout=1); break
        except OSError:
            time.sleep(0.2)
    with sync_playwright() as p:
        browser = p.chromium.launch(executable_path=os.environ.get("CHROMIUM"), args=["--no-sandbox", "--no-zygote"])
        page = browser.new_page(viewport={"width": 1280, "height": 800})
        errors = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on("dialog", lambda d: d.accept())
        page.goto("http://127.0.0.1:8098/")
        page.screenshot(path=shots + "/signin.png")
        page.get_by_placeholder("username").fill("admin")
        page.get_by_placeholder("password").fill("test-pass-123")
        page.get_by_role("button", name="Sign in").click()
        nav = page.get_by_role("navigation")
        go = lambda name: nav.get_by_role("button", name=name, exact=True).click()

        go("Stock")
        for field, value in [("barcode", "111"), ("name", "Milk 500ml"), ("price", "65"), ("vat %", "16"), ("reorder at", "5")]:
            page.get_by_placeholder(field, exact=True).fill(value)
        page.get_by_role("button", name="Save product").click()
        expect(page.get_by_role("cell", name="Milk 500ml").first).to_be_visible()
        go("Purchasing")
        page.get_by_placeholder("name", exact=True).fill("Dairy Co")
        page.get_by_placeholder("phone").fill("0700000000")
        page.get_by_role("button", name="Add supplier").click()
        expect(page.locator("select[name=s] option")).to_have_count(1)
        page.get_by_placeholder("quantity").fill("20")
        page.get_by_placeholder("unit cost").fill("50")
        page.get_by_role("button", name="Receive stock").click()
        go("Shifts")
        page.get_by_placeholder("Opening cash").fill("1000")
        page.get_by_role("button", name="Open shift").click()
        expect(page.get_by_role("cell", name="Open", exact=True)).to_be_visible()

        go("Point of Sale")
        page.get_by_role("button", name="Milk 500ml").first.click()
        page.get_by_role("button", name="Exact").click()
        page.screenshot(path=shots + "/pos.png")
        page.get_by_role("button", name="Complete sale").click()
        expect(page.get_by_text("Receipt #1")).to_be_visible()

        # A held sale comes back with its discount.
        page.get_by_role("button", name="Milk 500ml").first.click()
        off = page.get_by_label("Discount percent for Milk 500ml")
        off.fill("3")
        page.get_by_role("button", name="Hold", exact=True).click()
        page.get_by_role("button", name="Resume held sale 1").click()
        expect(off).to_have_value("3")
        page.get_by_role("button", name="Clear", exact=True).click()

        go("Dashboard")
        expect(page.get_by_text("1 sale so far")).to_be_visible()
        page.wait_for_timeout(1200)
        page.screenshot(path=shots + "/home.png", full_page=True)
        for tab in nav.locator("li button").all():
            tab.click()
            page.wait_for_timeout(200)
        go("Edit records")
        page.get_by_role("button", name="Edit", exact=True).click()
        page.get_by_label("Name").fill("Milk 500ml fresh")
        page.get_by_role("button", name="Save changes").click()
        expect(page.get_by_role("cell", name="Milk 500ml fresh")).to_be_visible()

        # Manager adds a customer with credit and a cashier.
        go("Customers")
        page.get_by_placeholder("Name", exact=True).fill("Amina")
        page.get_by_placeholder("Phone", exact=True).fill("0711111111")
        page.get_by_placeholder("Credit limit").fill("500")
        page.get_by_role("button", name="Save customer").click()
        expect(page.get_by_role("cell", name="Amina")).to_be_visible()
        go("Staff")
        page.get_by_placeholder("username").fill("jane")
        page.get_by_placeholder("password").fill("cashier-pass-1")
        page.get_by_role("button", name="Add cashier").click()
        page.wait_for_timeout(800)
        nav.get_by_role("button", name="Sign out").click()
        expect(page.get_by_text("Welcome back")).to_be_visible()

        # Cashier sells on credit, then returns it with manager approval.
        page.get_by_placeholder("username").fill("jane")
        page.get_by_placeholder("password").fill("cashier-pass-1")
        page.get_by_role("button", name="Sign in").click()
        expect(nav.get_by_role("button", name="Point of Sale")).to_be_visible()
        expect(nav.get_by_role("button", name="Dashboard")).to_have_count(0)
        go("Shifts")
        page.get_by_placeholder("Opening cash").fill("0")
        page.get_by_role("button", name="Open shift").click()
        expect(page.get_by_role("cell", name="Open", exact=True)).to_be_visible()
        go("Point of Sale")
        page.get_by_role("button", name="Milk 500ml").first.click()
        page.get_by_label("Customer").select_option(index=1)
        page.get_by_role("button", name="Credit", exact=True).click()
        page.get_by_role("button", name="Complete sale").click()
        expect(page.get_by_text("Receipt #2")).to_be_visible()
        go("Transactions")
        page.get_by_placeholder("Manager username").fill("admin")
        page.get_by_placeholder("Manager password").fill("test-pass-123")
        page.get_by_placeholder("Sale number").fill("2")
        page.get_by_placeholder("Item barcode").fill("111")
        page.get_by_placeholder("Quantity").fill("1")
        page.get_by_role("button", name="Return item").click()
        expect(page.get_by_placeholder("Manager password")).to_have_value("")
        go("Customers")
        expect(page.get_by_role("row", name="Amina 0711111111 0.00")).to_be_visible()
        go("Shifts")
        page.get_by_placeholder("Counted cash").fill("0")
        page.get_by_role("button", name="Close my shift").click()
        expect(page.get_by_role("cell", name="Open", exact=True)).to_have_count(0)
        page.screenshot(path=shots + "/shifts.png")
        nav.get_by_role("button", name="Sign out").click()
        expect(page.get_by_text("Welcome back")).to_be_visible()
        page.get_by_placeholder("username").fill("admin")
        page.get_by_placeholder("password").fill("test-pass-123")
        page.get_by_role("button", name="Sign in").click()

        page.set_viewport_size({"width": 390, "height": 800})
        go("Dashboard")
        page.wait_for_timeout(1200)
        page.screenshot(path=shots + "/phone.png")
        assert not errors, errors
        browser.close()
    print("BROWSER CHECKS PASSED")
finally:
    server.terminate()
