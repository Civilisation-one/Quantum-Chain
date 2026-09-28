// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Test} from "forge-std/Test.sol";
import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {TessarqVault} from "../src/TessarqVault.sol";

/// USDC stand-in: 6 decimals, and a blacklist like Circle's.
contract MockUSDC is ERC20 {
    mapping(address => bool) public blacklisted;

    constructor() ERC20("USD Coin", "USDC") {}

    function decimals() public pure override returns (uint8) {
        return 6;
    }

    function mint(address to, uint256 amount) external {
        _mint(to, amount);
    }

    function blacklist(address a) external {
        blacklisted[a] = true;
    }

    function _update(address from, address to, uint256 value) internal virtual override {
        require(!blacklisted[from] && !blacklisted[to], "blacklisted");
        super._update(from, to, value);
    }
}

/// Takes a 1% cut on transfers, to check the vault refuses such tokens.
contract FeeToken is MockUSDC {
    function _update(address from, address to, uint256 value) internal override {
        if (from != address(0) && to != address(0)) {
            super._update(from, address(0xdead), value / 100);
            value -= value / 100;
        }
        super._update(from, to, value);
    }
}

contract TessarqVaultTest is Test {
    uint256 constant USDC = 1e6;
    MockUSDC usdc;
    TessarqVault vault;
    address[] signers;
    address alice = makeAddr("alice");
    bytes32 constant TSRQ_ALICE = bytes32(uint256(0xa11ce));

    function setUp() public {
        vm.warp(10 days);
        usdc = new MockUSDC();
        for (uint256 i = 0; i < 5; i++) {
            signers.push(makeAddr(string(abi.encode("signer", i))));
        }
        vault = new TessarqVault(IERC20(address(usdc)), signers, 3, 250_000 * USDC, 50_000 * USDC);
        usdc.mint(alice, 1_000_000 * USDC);
        vm.prank(alice);
        usdc.approve(address(vault), type(uint256).max);
    }

    function _deposit(uint256 amount) internal returns (uint64) {
        vm.prank(alice);
        return vault.deposit(amount, TSRQ_ALICE);
    }

    function _approve(uint256 signer, uint64 id, address to, uint256 amount) internal {
        vm.prank(signers[signer]);
        vault.approveWithdrawal(id, to, amount);
    }

    // ---------------------------------------------------------------- deposits

    function test_depositsGetSequentialIdsAndEvents() public {
        vm.expectEmit(address(vault));
        emit TessarqVault.Deposit(0, alice, TSRQ_ALICE, 100 * USDC);
        assertEq(_deposit(100 * USDC), 0);
        assertEq(_deposit(5 * USDC), 1);
        assertEq(usdc.balanceOf(address(vault)), 105 * USDC);
        assertEq(vault.nextDepositId(), 2);
    }

    function test_depositChecks() public {
        vm.startPrank(alice);
        vm.expectRevert(TessarqVault.ZeroAmount.selector);
        vault.deposit(0, TSRQ_ALICE);
        vm.expectRevert(TessarqVault.ZeroRecipient.selector);
        vault.deposit(1, bytes32(0));
        vm.expectRevert(TessarqVault.VaultCapExceeded.selector);
        vault.deposit(250_001 * USDC, TSRQ_ALICE);
        vm.stopPrank();
    }

    function test_refusesFeeOnTransferTokens() public {
        FeeToken fee = new FeeToken();
        TessarqVault v = new TessarqVault(IERC20(address(fee)), signers, 3, type(uint256).max, type(uint256).max);
        fee.mint(alice, 1_000);
        vm.startPrank(alice);
        fee.approve(address(v), 1_000);
        vm.expectRevert(TessarqVault.FeeOnTransferToken.selector);
        v.deposit(1_000, TSRQ_ALICE);
        vm.stopPrank();
    }

    // ---------------------------------------------------------------- withdrawals

    function test_releasesAtThresholdExactlyOnce() public {
        _deposit(1_000 * USDC);
        address bob = makeAddr("bob");
        _approve(0, 7, bob, 400 * USDC);
        _approve(1, 7, bob, 400 * USDC);
        assertEq(usdc.balanceOf(bob), 0, "2 of 5 is below the threshold");
        _approve(2, 7, bob, 400 * USDC);
        assertEq(usdc.balanceOf(bob), 400 * USDC);
        assertTrue(vault.released(7));

        vm.prank(signers[3]);
        vm.expectRevert(abi.encodeWithSelector(TessarqVault.AlreadyReleased.selector, uint64(7)));
        vault.approveWithdrawal(7, bob, 400 * USDC);
    }

    function test_approvalsOfDifferentDetailsNeverCombine() public {
        _deposit(1_000 * USDC);
        address bob = makeAddr("bob");
        address mallory = makeAddr("mallory");
        _approve(0, 3, bob, 100 * USDC);
        _approve(1, 3, mallory, 100 * USDC); // a compromised signer names another recipient
        _approve(2, 3, bob, 900 * USDC); // or another amount
        assertEq(usdc.balanceOf(bob) + usdc.balanceOf(mallory), 0);
        _approve(3, 3, bob, 100 * USDC);
        _approve(4, 3, bob, 100 * USDC);
        assertEq(usdc.balanceOf(bob), 100 * USDC);
        assertEq(usdc.balanceOf(mallory), 0);
    }

    function test_onlySignersApproveAndNoneTwice() public {
        vm.prank(alice);
        vm.expectRevert(TessarqVault.NotSigner.selector);
        vault.approveWithdrawal(0, alice, 1);
        _approve(0, 0, alice, 1);
        vm.prank(signers[0]);
        vm.expectRevert(TessarqVault.AlreadyApproved.selector);
        vault.approveWithdrawal(0, alice, 1);
    }

    function test_dailyLimitResetsAtUtcMidnight() public {
        _deposit(200_000 * USDC);
        address bob = makeAddr("bob");
        for (uint256 s = 0; s < 3; s++) {
            _approve(s, 0, bob, 40_000 * USDC);
        }
        _approve(0, 1, bob, 20_000 * USDC);
        _approve(1, 1, bob, 20_000 * USDC);
        vm.prank(signers[2]);
        vm.expectRevert(TessarqVault.DailyLimitExceeded.selector);
        vault.approveWithdrawal(1, bob, 20_000 * USDC);

        vm.warp(block.timestamp - (block.timestamp % 1 days) + 1 days);
        _approve(2, 1, bob, 20_000 * USDC);
        assertEq(usdc.balanceOf(bob), 60_000 * USDC);
    }

    function test_blacklistedRecipientCannotBeReleasedAndFundsStay() public {
        _deposit(1_000 * USDC);
        address bad = makeAddr("sanctioned");
        usdc.blacklist(bad);
        _approve(0, 0, bad, 10 * USDC);
        _approve(1, 0, bad, 10 * USDC);
        vm.prank(signers[2]);
        vm.expectRevert(bytes("blacklisted"));
        vault.approveWithdrawal(0, bad, 10 * USDC);
        assertFalse(vault.released(0));
        assertEq(usdc.balanceOf(address(vault)), 1_000 * USDC);
    }

    // ---------------------------------------------------------------- pause and governance

    function test_oneSignerPausesAndThresholdResumes() public {
        _deposit(100 * USDC);
        vm.prank(alice);
        vm.expectRevert(TessarqVault.NotSigner.selector);
        vault.pause();
        vm.prank(signers[4]);
        vault.pause();

        vm.prank(alice);
        vm.expectRevert(TessarqVault.IsPaused.selector);
        vault.deposit(1, TSRQ_ALICE);
        vm.prank(signers[0]);
        vm.expectRevert(TessarqVault.IsPaused.selector);
        vault.approveWithdrawal(0, alice, 1);

        for (uint256 s = 0; s < 2; s++) {
            vm.prank(signers[s]);
            vault.approveUnpause(0);
        }
        assertTrue(vault.paused());
        vm.prank(signers[2]);
        vault.approveUnpause(0);
        assertFalse(vault.paused());
        _deposit(1);
    }

    function test_replacingSignersVoidsOldApprovals() public {
        _deposit(1_000 * USDC);
        address bob = makeAddr("bob");
        _approve(0, 0, bob, 50 * USDC);
        _approve(1, 0, bob, 50 * USDC);

        address[] memory next = new address[](3);
        (next[0], next[1], next[2]) = (signers[2], signers[3], makeAddr("new"));
        for (uint256 s = 0; s < 3; s++) {
            vm.prank(signers[s]);
            vault.approveSigners(next, 2, 0);
        }
        assertEq(vault.threshold(), 2);
        assertFalse(vault.isSigner(signers[0]));
        assertTrue(vault.isSigner(next[2]));

        // Signers 0 and 1's approvals belong to the old set; one new approval isn't enough.
        _approve(2, 0, bob, 50 * USDC);
        assertEq(usdc.balanceOf(bob), 0);
        vm.prank(next[2]);
        vault.approveWithdrawal(0, bob, 50 * USDC);
        assertEq(usdc.balanceOf(bob), 50 * USDC);
    }

    function test_badSignerSetsAreRefused() public {
        address[] memory two = new address[](2);
        (two[0], two[1]) = (makeAddr("x"), makeAddr("y"));
        vm.expectRevert(TessarqVault.BadSignerSet.selector);
        new TessarqVault(IERC20(address(usdc)), two, 1, 1, 1); // 1 of 2 isn't a majority
        (two[1]) = two[0];
        vm.expectRevert(TessarqVault.BadSignerSet.selector);
        new TessarqVault(IERC20(address(usdc)), two, 2, 1, 1); // duplicate
    }

    function test_limitsChangeOnlyAtThreshold() public {
        for (uint256 s = 0; s < 2; s++) {
            vm.prank(signers[s]);
            vault.approveLimits(1, 1, 0);
        }
        assertEq(vault.vaultCap(), 250_000 * USDC, "2 of 5 changes nothing");
        vm.prank(signers[2]);
        vault.approveLimits(500_000 * USDC, 100_000 * USDC, 0);
        assertEq(vault.vaultCap(), 250_000 * USDC, "a different change doesn't combine");
        vm.prank(signers[2]);
        vault.approveLimits(1, 1, 0);
        assertEq((vault.vaultCap()), 1);
        vm.prank(signers[3]);
        vm.expectRevert(TessarqVault.AlreadyExecuted.selector);
        vault.approveLimits(1, 1, 0);
    }

    // ---------------------------------------------------------------- fuzz

    function testFuzz_depositAmountsAreBounded(uint256 amount) public {
        amount = bound(amount, 1, 250_000 * USDC);
        uint64 id = _deposit(amount);
        assertEq(id, 0);
        assertEq(usdc.balanceOf(address(vault)), amount);
    }
}

/// Random deposits and approvals (honest and conflicting) by the handler; the vault's USDC always
/// equals deposits minus releases, and no withdrawal id is released twice.
contract VaultHandler is Test {
    TessarqVault public vault;
    MockUSDC public usdc;
    address[] public signers;
    uint256 public deposited;
    uint256 public releasedTotal;
    mapping(uint64 => uint256) public timesReleased;
    uint64 public maxId;

    constructor(TessarqVault v, MockUSDC u, address[] memory s) {
        (vault, usdc, signers) = (v, u, s);
        usdc.mint(address(this), type(uint128).max);
        usdc.approve(address(vault), type(uint256).max);
    }

    function deposit(uint256 amount) external {
        amount = bound(amount, 1, 10_000e6);
        if (usdc.balanceOf(address(vault)) + amount > vault.vaultCap()) return;
        vault.deposit(amount, bytes32(uint256(1)));
        deposited += amount;
    }

    function approve(uint256 signer, uint64 id, uint256 recipientSeed, uint256 amount) external {
        id = uint64(bound(id, 0, 5));
        amount = bound(amount, 1, 3) * 1_000e6; // few distinct amounts, so thresholds are reached
        address recipient = address(uint160(bound(recipientSeed, 1, 2)));
        address s = signers[bound(signer, 0, signers.length - 1)];
        uint256 before = usdc.balanceOf(recipient);
        vm.prank(s);
        try vault.approveWithdrawal(id, recipient, amount) {
            uint256 got = usdc.balanceOf(recipient) - before;
            if (got > 0) {
                releasedTotal += got;
                timesReleased[id]++;
            }
        } catch {}
    }

    function nextDay() external {
        vm.warp(block.timestamp + 1 days);
    }
}

contract TessarqVaultInvariants is Test {
    TessarqVault vault;
    MockUSDC usdc;
    VaultHandler handler;

    function setUp() public {
        usdc = new MockUSDC();
        address[] memory signers = new address[](5);
        for (uint256 i = 0; i < 5; i++) {
            signers[i] = makeAddr(string(abi.encode("signer", i)));
        }
        vault = new TessarqVault(IERC20(address(usdc)), signers, 3, 1_000_000e6, 20_000e6);
        handler = new VaultHandler(vault, usdc, signers);
        targetContract(address(handler));
    }

    function invariant_balanceIsDepositsMinusReleases() public view {
        assertEq(usdc.balanceOf(address(vault)), handler.deposited() - handler.releasedTotal());
    }

    function invariant_noIdReleasedTwice() public view {
        for (uint64 id = 0; id <= 5; id++) {
            assertLe(handler.timesReleased(id), 1);
        }
    }

    function invariant_withinCap() public view {
        assertLe(usdc.balanceOf(address(vault)), vault.vaultCap());
    }
}
