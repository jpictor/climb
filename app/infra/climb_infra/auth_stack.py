"""
Sign-in: Cognito user pool with Hosted UI, optional email sign-up, the social
identity providers listed for the environment in environments.json, and an optional cap
on the number of accounts (maxUsers).

Provider credentials live in one Secrets Manager secret per environment,
climb/<env>/identity-providers, as JSON (only the providers you enable need
their keys):
    google_client_id, google_client_secret,
    facebook_app_id, facebook_app_secret,
    apple_services_id, apple_team_id, apple_key_id, apple_private_key,
    amazon_client_id, amazon_client_secret
CloudFormation resolves them at deploy time; they never appear in templates.
"""

import hashlib
from pathlib import Path

from aws_cdk import CfnOutput, Duration, RemovalPolicy, SecretValue, Stack
from aws_cdk import aws_cloudwatch as cloudwatch
from aws_cdk import aws_cognito as cognito
from aws_cdk import aws_iam as iam
from aws_cdk import aws_lambda as lambda_
from aws_cdk import aws_logs as logs
from constructs import Construct

from .config import RESEARCH_CALLBACK_URL, SYSOP_GROUP, ClimbConfig

TRIGGERS = Path(__file__).resolve().parents[2] / "backend" / "climb_auth"   # Cognito trigger code


class ClimbAuthStack(Stack):
    def __init__(self, scope: Construct, cid: str, *, cfg: ClimbConfig, **kwargs):
        super().__init__(scope, cid, description=f"Climb {cfg.env_name}: sign-in (Cognito)", **kwargs)

        self.user_pool = cognito.UserPool(
            self, "UserPool",
            user_pool_name=f"climb-{cfg.env_name}",
            self_sign_up_enabled=cfg.allow_email_sign_in,
            sign_in_aliases=cognito.SignInAliases(email=True),
            auto_verify=cognito.AutoVerifiedAttrs(email=True),
            standard_attributes=cognito.StandardAttributes(
                email=cognito.StandardAttribute(required=False, mutable=True),
                given_name=cognito.StandardAttribute(required=False, mutable=True),
                family_name=cognito.StandardAttribute(required=False, mutable=True),
                fullname=cognito.StandardAttribute(required=False, mutable=True),
            ),
            password_policy=cognito.PasswordPolicy(min_length=10),
            account_recovery=cognito.AccountRecovery.EMAIL_ONLY,
            # Sign-up and password-reset codes. With sesFromEmail set in environments.json they go out through
            # SES from the zone's verified domain (DKIM-signed); otherwise Cognito's own sender.
            email=(cognito.UserPoolEmail.with_ses(
                from_email=cfg.ses_from_email, from_name="Climb",
                ses_region=cfg.region, ses_verified_domain=cfg.zone_name)
                if cfg.ses_from_email else cognito.UserPoolEmail.with_cognito()),
            user_verification=cognito.UserVerificationConfig(
                email_style=cognito.VerificationEmailStyle.CODE,
                email_subject="Your Climb verification code",
                email_body=("Your Climb verification code is {####}. Enter it on the Climb page that asked for it "
                            "to finish creating your account. If you didn't sign up for Climb, you can ignore "
                            "this email."),
            ),
            mfa=cognito.Mfa.OPTIONAL,
            mfa_second_factor=cognito.MfaSecondFactor(otp=True, sms=False),
            deletion_protection=cfg.retain_data,
            removal_policy=RemovalPolicy.RETAIN if cfg.retain_data else RemovalPolicy.DESTROY,
        )

        # Sign-up cap (maxUsers in environments.json): the pre sign-up trigger turns new accounts away once the
        # pool holds that many (app/backend/climb_auth/pre_sign_up.py).
        self.sign_up_errors = None   # the trigger's own failures, for the alarm in api_stack.py
        if cfg.max_users:
            cap_logs = logs.LogGroup(self, "PreSignUpLogs", retention=logs.RetentionDays.ONE_MONTH,
                                     removal_policy=RemovalPolicy.DESTROY)
            cap = lambda_.Function(
                self, "PreSignUpFn", handler="pre_sign_up.handler",
                description=f"Closes sign-up at {cfg.max_users} accounts",
                runtime=lambda_.Runtime.PYTHON_3_12, architecture=lambda_.Architecture.ARM_64,
                code=lambda_.Code.from_asset(str(TRIGGERS), exclude=["__pycache__", "*.pyc", "__init__.py"]),
                memory_size=128, timeout=Duration.seconds(5),   # Cognito waits 5 s for a trigger
                environment={"MAX_USERS": str(cfg.max_users)},
                log_group=cap_logs,
            )
            # Turning a sign-up away at the cap is the trigger raising on purpose, so the function's Errors
            # metric counts it. These count only the failures: other errors, and timeouts.
            namespace, metric = f"Climb/{cfg.env_name}", "SignUpTriggerErrors"
            for fid, pattern in (("PreSignUpErrorLines", '"[ERROR]" -"Climb is limited"'),
                                 ("PreSignUpTimeouts", '"Task timed out"')):
                logs.MetricFilter(self, fid, log_group=cap_logs, metric_namespace=namespace, metric_name=metric,
                                  filter_pattern=logs.FilterPattern.literal(pattern), metric_value="1")
            self.sign_up_errors = cloudwatch.Metric(namespace=namespace, metric_name=metric, statistic="Sum",
                                                    period=Duration.minutes(5))
            self.user_pool.add_trigger(cognito.UserPoolOperation.PRE_SIGN_UP, cap)
            # Counting needs ListUsers on this pool. It's a separate policy, not the function's default
            # one: the pool refers to the function, so the function can't wait on anything that refers
            # to the pool (CloudFormation would see a cycle).
            cap.role.attach_inline_policy(iam.Policy(self, "PreSignUpCountUsers", statements=[
                iam.PolicyStatement(actions=["cognito-idp:ListUsers"], resources=[self.user_pool.user_pool_arn]),
            ]))

        secret = cfg.idp_secret_name

        def value(key):
            return SecretValue.secrets_manager(secret, json_field=key)

        def text(key):  # non-secret IDs, or props that only accept strings: still a deploy-time reference
            return value(key).unsafe_unwrap()

        providers, supported = [], []
        if cfg.allow_email_sign_in:
            supported.append(cognito.UserPoolClientIdentityProvider.COGNITO)
        if "Google" in cfg.identity_providers:
            providers.append(cognito.UserPoolIdentityProviderGoogle(
                self, "Google", user_pool=self.user_pool,
                client_id=text("google_client_id"), client_secret_value=value("google_client_secret"),
                scopes=["openid", "email", "profile"],
                attribute_mapping=cognito.AttributeMapping(
                    email=cognito.ProviderAttribute.GOOGLE_EMAIL,
                    given_name=cognito.ProviderAttribute.GOOGLE_GIVEN_NAME,
                    family_name=cognito.ProviderAttribute.GOOGLE_FAMILY_NAME,
                    fullname=cognito.ProviderAttribute.GOOGLE_NAME),
            ))
            supported.append(cognito.UserPoolClientIdentityProvider.GOOGLE)
        if "Facebook" in cfg.identity_providers:
            providers.append(cognito.UserPoolIdentityProviderFacebook(
                self, "Facebook", user_pool=self.user_pool,
                client_id=text("facebook_app_id"), client_secret=text("facebook_app_secret"),
                scopes=["public_profile", "email"],
                attribute_mapping=cognito.AttributeMapping(
                    email=cognito.ProviderAttribute.FACEBOOK_EMAIL,
                    given_name=cognito.ProviderAttribute.FACEBOOK_FIRST_NAME,
                    family_name=cognito.ProviderAttribute.FACEBOOK_LAST_NAME,
                    fullname=cognito.ProviderAttribute.FACEBOOK_NAME),
            ))
            supported.append(cognito.UserPoolClientIdentityProvider.FACEBOOK)
        if "SignInWithApple" in cfg.identity_providers:
            providers.append(cognito.UserPoolIdentityProviderApple(
                self, "Apple", user_pool=self.user_pool,
                client_id=text("apple_services_id"), team_id=text("apple_team_id"),
                key_id=text("apple_key_id"), private_key_value=value("apple_private_key"),
                scopes=["name", "email"],
                attribute_mapping=cognito.AttributeMapping(
                    email=cognito.ProviderAttribute.APPLE_EMAIL,
                    given_name=cognito.ProviderAttribute.APPLE_FIRST_NAME,
                    family_name=cognito.ProviderAttribute.APPLE_LAST_NAME),
            ))
            supported.append(cognito.UserPoolClientIdentityProvider.APPLE)
        if "LoginWithAmazon" in cfg.identity_providers:
            providers.append(cognito.UserPoolIdentityProviderAmazon(
                self, "Amazon", user_pool=self.user_pool,
                client_id=text("amazon_client_id"), client_secret=text("amazon_client_secret"),
                scopes=["profile"],
                attribute_mapping=cognito.AttributeMapping(
                    email=cognito.ProviderAttribute.AMAZON_EMAIL,
                    fullname=cognito.ProviderAttribute.AMAZON_NAME),
            ))
            supported.append(cognito.UserPoolClientIdentityProvider.AMAZON)

        self.client = self.user_pool.add_client(
            "WebClient",
            user_pool_client_name=f"climb-web-{cfg.env_name}",
            generate_secret=False,  # browser app: no client secret
            # The site's own sign-in and sign-up pages call Cognito directly (USER_PASSWORD_AUTH over TLS,
            # straight from the browser to Cognito; the API never sees a password), then refresh tokens.
            # The Hosted UI (authorization code + PKCE) is still used for social providers.
            auth_flows=cognito.AuthFlow(user_password=True),
            o_auth=cognito.OAuthSettings(
                flows=cognito.OAuthFlows(authorization_code_grant=True),
                scopes=[cognito.OAuthScope.OPENID, cognito.OAuthScope.EMAIL, cognito.OAuthScope.PROFILE],
                callback_urls=[f"{cfg.site_origin}/auth/callback"],
                logout_urls=[f"{cfg.site_origin}/"],
            ),
            supported_identity_providers=supported,
            prevent_user_existence_errors=True,
            access_token_validity=Duration.hours(1),
            id_token_validity=Duration.hours(1),
            refresh_token_validity=Duration.days(30),
        )
        for p in providers:
            self.client.node.add_dependency(p)

        # Research CLI (research/climb-lab): same users and sign-in page, but the code comes back to a
        # one-shot server on localhost (authorization code + PKCE, no secret). Hosted UI sign-in and
        # refresh only: no direct password or SRP sign-in with this client.
        self.research_client = None
        if cfg.research_client:
            self.research_client = self.user_pool.add_client(
                "ResearchClient",
                user_pool_client_name=f"climb-lab-{cfg.env_name}",
                generate_secret=False,
                auth_flows=cognito.AuthFlow(user_srp=False),
                o_auth=cognito.OAuthSettings(
                    flows=cognito.OAuthFlows(authorization_code_grant=True),
                    scopes=[cognito.OAuthScope.OPENID, cognito.OAuthScope.EMAIL, cognito.OAuthScope.PROFILE],
                    callback_urls=[RESEARCH_CALLBACK_URL],
                ),
                supported_identity_providers=supported,
                prevent_user_existence_errors=True,
                enable_token_revocation=True,
                access_token_validity=Duration.hours(1),
                id_token_validity=Duration.hours(1),
                refresh_token_validity=Duration.days(30),
            )
            for p in providers:
                self.research_client.node.add_dependency(p)

        # System operators: members see the Sysop page; the API checks the cognito:groups claim.
        # Membership comes from "sysops" in environments.json (emails of accounts that already exist).
        sysop_group = cognito.CfnUserPoolGroup(
            self, "SysopGroup", user_pool_id=self.user_pool.user_pool_id, group_name=SYSOP_GROUP,
            description="System operators: the Sysop page and its admin API (cdk.json: sysops)",
        )
        for email in cfg.sysops:
            cognito.CfnUserPoolUserToGroupAttachment(
                self, f"Sysop{hashlib.sha1(email.encode()).hexdigest()[:10]}",
                user_pool_id=self.user_pool.user_pool_id,
                group_name=sysop_group.ref,  # the group's name; also orders creation after the group
                username=email,
            )

        self.domain = self.user_pool.add_domain(
            "HostedUiDomain",
            cognito_domain=cognito.CognitoDomainOptions(domain_prefix=cfg.cognito_domain_prefix),
            managed_login_version=cognito.ManagedLoginVersion.CLASSIC_HOSTED_UI,
        )
        self.hosted_ui_url = f"https://{cfg.cognito_domain_prefix}.auth.{cfg.region}.amazoncognito.com"
        self.issuer = f"https://cognito-idp.{cfg.region}.amazonaws.com/{self.user_pool.user_pool_id}"

        CfnOutput(self, "UserPoolId", value=self.user_pool.user_pool_id)
        CfnOutput(self, "UserPoolClientId", value=self.client.user_pool_client_id)
        CfnOutput(self, "ResearchClientId",
                  value=self.research_client.user_pool_client_id if self.research_client else "none")
        CfnOutput(self, "HostedUiUrl", value=self.hosted_ui_url)
        CfnOutput(self, "IdentityProviders", value=",".join(cfg.identity_providers) or "none")
        CfnOutput(self, "AllowEmailSignIn", value="true" if cfg.allow_email_sign_in else "false")
        CfnOutput(self, "MaxUsers", value=str(cfg.max_users) if cfg.max_users else "none")
